//! Hermetic parse-corpus parity tests against real hledger `print -O json`.
//!
//! Each `fixtures/corpus/*.journal` is a focused snippet adapted (mostly
//! verbatim) from hledger's own parse tests under `hledger/test/journal/*.test`.
//! `scripts/gen-corpus.sh` captured `hledger -f FILE print -O json` into the
//! committed sibling `*.print.json` goldens, so this test runs without hledger
//! installed. For every fixture we `parse_journal` + serialize the transactions
//! and semantic-diff against the golden, reusing the `common` comparator (which
//! ignores `floatingPoint` and `sourceName` everywhere).
//!
//! `fixtures/corpus/errors/*.journal` are journals hledger REJECTS; we assert
//! our parser rejects them too.
//!
//! # hledger 2 (plan 55)
//!
//! Ledgeline reads every book the way hledger 2.0 does (D1), so hledger 2 is
//! the primary oracle: every `fixtures/corpus/*.journal` and every
//! `fixtures/corpus/hledger2/*.journal` (one per row of plan 55 §3.2) has a
//! `*.print-2.json` golden from hledger 2, compared by
//! [`corpus_matches_hledger2_print`]. The hledger 1.52 goldens stay as the
//! compatibility assertion that plain books read as they always did. Where
//! hledger 2's numbers need a later work package (lot selection, inferred
//! gains, alias canonicalisation), the fixture is listed in [`DIVERGENCES_2`]
//! with the WP that closes it, and the test asserts it still diverges.
//!
//! `fixtures/corpus/hledger2/errors/*.journal` are hledger 2's NEW strictness
//! errors (hledger 1.52 accepted them): Ledgeline must still open them and
//! report a `strict-syntax` finding.
//!
//! Fixtures our parser cannot yet reproduce are enumerated in [`GAPS`], each
//! with a `// GAP:` note naming the missing feature and the concrete hledger vs
//! ours discrepancy. GAP cases are NOT held to parity — but the test DOES assert
//! each still diverges, so if a later parser fix makes one match, the test goes
//! red to prompt removing the stale entry. This keeps `cargo test` green while
//! the gaps stay visible and honest. Per the task, the parser is NOT modified to
//! close these here.

mod common;

use common::{compare, compare_with};
use ledgeline_core::model::FindingKind;
use ledgeline_core::{parse_journal, wire};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Known parser gaps: fixture stem -> one-line reason. Each entry currently
/// diverges from hledger's golden (the test enforces that). Kept alphabetized.
const GAPS: &[(&str, &str)] = &[
    // GAP: no per-commodity canonical style — a commodity that never appears
    // with a decimal mark (e.g. `-1712 D`) should have asdecimalmark null; we
    // always emit ".".
    (
        "precision",
        "asdecimalmark is '.' for a no-decimal commodity where hledger emits null",
    ),
];

/// Known divergences from hledger 2's golden: fixture stem -> reason, naming
/// the plan 55 work package that closes it. Each must still diverge.
const DIVERGENCES_2: &[(&str, &str)] = &[
    (
        "include-csv",
        "decision: Ledgeline does not convert an included CSV (csv-include diagnostic instead)",
    ),
    (
        "precision",
        "GAP: asdecimalmark is '.' for a no-decimal commodity where hledger emits null",
    ),
];

/// Plain fixtures that hledger 2.0 reads differently from 1.52, and that
/// Ledgeline therefore reads differently from their 1.52 golden ON PURPOSE
/// (plan 55 D1). Each matches its `*.print-2.json`; the 1.52 test asserts it
/// still differs from `*.print.json`, so the list cannot go stale.
const READS_AS_HLEDGER2: &[(&str, &str)] = &[(
    "inferred-zero-commodity",
    "hledger 2 drops the zero commodity from a mixed inferred amount ([-3 AAPL], not [$0.00, -3 AAPL])",
)];

/// The reason string if `stem` is a known gap, or a fixture read as hledger 2
/// reads it where 1.52 differs.
fn gap_reason(stem: &str) -> Option<&'static str> {
    GAPS.iter()
        .chain(READS_AS_HLEDGER2)
        .find(|(name, _)| *name == stem)
        .map(|(_, reason)| *reason)
}

/// The `fixtures/corpus/` directory.
fn corpus_dir() -> PathBuf {
    common::fixtures_dir().join("corpus")
}

/// The `*.journal` files directly in `dir`, sorted by name.
fn journals_in(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "journal"))
        .collect();
    paths.sort();
    paths
}

/// A fixture's stem (`numbers.journal` -> `numbers`).
fn stem(path: &Path) -> String {
    path.file_stem()
        .expect("journal has a stem")
        .to_string_lossy()
        .into_owned()
}

/// Parse + serialize `journal_path` and semantic-diff against its
/// `*.print.json` golden. `Err` carries a parse error or the first JSON-path
/// mismatch — either way, "diverges from hledger".
fn print_case_result(journal_path: &Path) -> Result<(), String> {
    let golden_path = journal_path.with_extension("print.json");
    let text = std::fs::read_to_string(journal_path)
        .map_err(|e| format!("read {}: {e}", journal_path.display()))?;
    let source_name = journal_path.to_string_lossy().to_string();
    let journal = parse_journal(&text, &source_name).map_err(|e| format!("parse error: {e}"))?;
    let actual = wire::journal_to_value(&journal).map_err(|e| format!("serialize error: {e}"))?;
    let golden = std::fs::read_to_string(&golden_path)
        .map_err(|e| format!("read {}: {e}", golden_path.display()))?;
    let expected: Value =
        serde_json::from_str(&golden).map_err(|e| format!("golden parse error: {e}"))?;
    compare("$", &expected, &actual)
}

#[test]
fn corpus_matches_hledger_print() {
    let dir = corpus_dir();
    let print_cases = journals_in(&dir);
    assert!(
        !print_cases.is_empty(),
        "no corpus fixtures found in {} (run scripts/gen-corpus.sh)",
        dir.display()
    );

    let mut failures: Vec<String> = Vec::new();
    let mut stale_gaps: Vec<String> = Vec::new();
    let mut gap_notes: Vec<String> = Vec::new();
    let mut passed = 0usize;

    for journal_path in &print_cases {
        let stem = stem(journal_path);
        let result = print_case_result(journal_path);
        match (gap_reason(&stem), result) {
            // Expected-good fixture: must match hledger exactly.
            (None, Ok(())) => passed += 1,
            (None, Err(message)) => failures.push(format!("{stem}: {message}")),
            // Known gap: confirm it still diverges (parse error or mismatch), and
            // record the current discrepancy so the gap is self-documenting.
            (Some(reason), Err(message)) => {
                gap_notes.push(format!("{stem} [{reason}] -> {message}"));
            }
            (Some(reason), Ok(())) => stale_gaps.push(format!(
                "{stem}: now matches hledger — remove it from GAPS (was: {reason})"
            )),
        }
    }

    // Error fixtures: journals hledger rejects, which our parser must reject too.
    let errors_dir = dir.join("errors");
    let error_cases = journals_in(&errors_dir);
    assert!(
        !error_cases.is_empty(),
        "no error fixtures found in {}",
        errors_dir.display()
    );
    let mut errors_confirmed = 0usize;
    for journal_path in &error_cases {
        let stem = stem(journal_path);
        let text = std::fs::read_to_string(journal_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", journal_path.display()));
        let source_name = journal_path.to_string_lossy().to_string();
        match parse_journal(&text, &source_name) {
            Err(_) => errors_confirmed += 1,
            Ok(_) => failures.push(format!(
                "errors/{stem}: hledger rejects this journal but our parser accepted it"
            )),
        }
    }

    println!(
        "corpus: {passed} pass, {} gaps confirmed, {errors_confirmed} error fixtures reject",
        gap_notes.len()
    );
    for note in &gap_notes {
        println!("  GAP {note}");
    }

    let mut problems = failures;
    problems.extend(stale_gaps);
    assert!(
        problems.is_empty(),
        "corpus parity problems:\n  - {}",
        problems.join("\n  - ")
    );
}

/// Parse + serialize `journal_path` as Ledgeline serves it (with hledger 2's
/// lot tracking, plan 55 WP5) and semantic-diff against its hledger 2 golden
/// (`*.print-2.json`).
///
/// hledger 1.52's `ptype` is ignored (the wire keeps it beside `preal`, plan 55
/// D6). Of hledger's hidden tags only lot tracking's (`_ptype`,
/// `_generated-posting`, `_feesplit-posting`) are served; the rest (equity
/// conversion tagging) are dropped from the golden.
fn print2_case_result(journal_path: &Path) -> Result<(), String> {
    let golden_path = journal_path.with_extension("print-2.json");
    let text = std::fs::read_to_string(journal_path)
        .map_err(|e| format!("read {}: {e}", journal_path.display()))?;
    let source_name = journal_path.to_string_lossy().to_string();
    let journal = parse_journal(&text, &source_name).map_err(|e| format!("parse error: {e}"))?;
    // As served: with hledger 2's lot tracking (plan 55 WP5).
    let journal = ledgeline_core::lots::apply_journal(&journal);
    let actual = wire::journal_to_value(&journal).map_err(|e| format!("serialize error: {e}"))?;
    let golden = std::fs::read_to_string(&golden_path)
        .map_err(|e| format!("read {}: {e}", golden_path.display()))?;
    let mut expected: Value =
        serde_json::from_str(&golden).map_err(|e| format!("golden parse error: {e}"))?;
    drop_hidden_tags(
        &mut expected,
        &["_ptype", "_generated-posting", "_feesplit-posting"],
    );
    naturalise(&mut expected);
    compare_with(
        "$",
        &expected,
        &actual,
        &["floatingPoint", "sourceName", "ptype"],
    )
}

/// hledger's `NaturalPrecision` (`asprecision: null`, an amount lot
/// processing computed) shows every digit: the quantity's own places, which
/// is how Ledgeline serves it.
fn naturalise(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let places = map
                .get("aquantity")
                .and_then(|q| q.get("decimalPlaces"))
                .cloned();
            if let (Some(places), Some(Value::Object(style))) = (places, map.get_mut("astyle"))
                && style.get("asprecision").is_some_and(Value::is_null)
            {
                style.insert("asprecision".to_string(), places);
            }
            map.values_mut().for_each(naturalise);
        }
        Value::Array(items) => items.iter_mut().for_each(naturalise),
        _ => {}
    }
}

/// Remove `_`-prefixed (hidden) tags from every `ptags` list in `value`,
/// except the lot-tracking ones Ledgeline serves (`keep`).
fn drop_hidden_tags(value: &mut Value, keep: &[&str]) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if key == "ptags"
                    && let Value::Array(tags) = child
                {
                    tags.retain(|tag| {
                        tag.get(0)
                            .and_then(Value::as_str)
                            .is_none_or(|name| !name.starts_with('_') || keep.contains(&name))
                    });
                } else {
                    drop_hidden_tags(child, keep);
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| drop_hidden_tags(item, keep)),
        _ => {}
    }
}

#[test]
fn corpus_matches_hledger2_print() {
    let dir = corpus_dir();
    let mut cases = journals_in(&dir);
    cases.extend(journals_in(&dir.join("hledger2")));
    assert!(
        cases.len() > 60,
        "expected the full corpus, found {}",
        cases.len()
    );

    let mut problems: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut passed = 0usize;
    for path in &cases {
        let stem = stem(path);
        let known = DIVERGENCES_2
            .iter()
            .find(|(name, _)| *name == stem)
            .map(|(_, reason)| *reason);
        match (known, print2_case_result(path)) {
            (None, Ok(())) => passed += 1,
            (None, Err(message)) => problems.push(format!("{stem}: {message}")),
            (Some(reason), Err(message)) => notes.push(format!("{stem} [{reason}] -> {message}")),
            (Some(reason), Ok(())) => problems.push(format!(
                "{stem}: now matches hledger 2 — remove it from DIVERGENCES_2 (was: {reason})"
            )),
        }
    }
    println!(
        "hledger 2 corpus: {passed} pass, {} known divergences",
        notes.len()
    );
    for note in &notes {
        println!("  DIVERGES {note}");
    }
    assert!(
        problems.is_empty(),
        "hledger 2 corpus parity problems:\n  - {}",
        problems.join("\n  - ")
    );
}

#[test]
fn hledger2_strictness_errors_open_with_a_finding() {
    let dir = corpus_dir().join("hledger2").join("errors");
    let cases = journals_in(&dir);
    assert!(
        !cases.is_empty(),
        "no strictness fixtures in {}",
        dir.display()
    );
    for path in &cases {
        let text = std::fs::read_to_string(path).expect("readable");
        let journal = parse_journal(&text, &path.to_string_lossy()).unwrap_or_else(|e| {
            panic!(
                "{}: hledger 1.52 opens this, so must we: {e}",
                path.display()
            )
        });
        let strict: Vec<_> = journal
            .findings
            .iter()
            .filter(|finding| finding.kind == FindingKind::Strict)
            .collect();
        assert!(
            !strict.is_empty(),
            "{}: expected a strict-syntax finding",
            path.display()
        );
        let diagnostics = wire::journal_to_all_diagnostics(&journal);
        let value = serde_json::to_value(&diagnostics).expect("serializes");
        assert!(
            value
                .as_array()
                .is_some_and(|all| all.iter().any(|d| d["rule"] == "strict-syntax")),
            "{}: the finding reaches the wire: {value}",
            path.display()
        );
    }
}
