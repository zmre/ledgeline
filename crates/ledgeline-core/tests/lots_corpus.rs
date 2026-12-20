//! hledger 2 lot-tracking parity.
//!
//! `fixtures/corpus/hledger2/lots/*.journal` are the input journals of
//! hledger 2.0's own lot tests (and of its cost-basis inference tests:
//! `infer-costbasis`, `infer-cost`, `errors/basis.j`, `query-amt` #6) and its
//! `examples/lots/` journals (copied under
//! hledger's GPL-3.0-or-later licence, each with a provenance header), plus
//! Ledgeline's own `ll-*.journal` fixtures. `scripts/gen-lots-corpus.sh`
//! captured, with the hledger 2 `flake.nix` builds (a commit on hledger's
//! `main`, 2.0.99):
//!
//! - `*.print-2.json`: `print -O json`, the collapsed view Ledgeline serves
//!   ([`lots::apply_journal`]);
//! - `*.lots-2.json`: `bal --lots -N --flat -O json`, reduced to each
//!   account's (lot subaccount's) balance;
//! - `*.error-2.txt`: hledger 2's message, for a journal it refuses.
//!
//! Each accepted fixture must match both goldens; each refused one must open
//! in Ledgeline with a `lots` finding (or an unbalanced entry) whose message
//! hledger's error contains. Known divergences are listed in [`DIVERGENCES`]
//! with the reason, and the test asserts each still diverges.

mod common;

use ledgeline_core::decimal::Dec;
use ledgeline_core::model::{FindingKind, Journal};
use ledgeline_core::{lots, parse_journal, wire};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Pre-existing, not lots: equity conversion postings (hledger's
/// `_cost-posting`/`_conversion-posting` pairing) are matched only in entries
/// lot tracking processes; an entry with no lotful amount keeps no marks.
const CONVERSIONS: &str =
    "pre-existing: conversion postings are only marked in lot entries; this one has no lots";

/// Fixture stem → why Ledgeline differs from hledger 2. Each must still
/// differ.
const DIVERGENCES: &[(&str, &str)] = &[
    (
        "lots-acquire-09",
        "hledger bug, not copied: a label with a colon (`\"12:05\"`) hides the lot \
         subaccount from hledger's lot-subaccount test, so its collapsed view keeps the lot \
         name in the account",
    ),
    (
        "lots-acquire-entries-01",
        "pre-existing: hledger infers a `@@` conversion cost on a plain two-commodity entry; \
         Ledgeline accepts the entry without writing one onto the amount",
    ),
    (
        "lots-dispose-35",
        "pre-existing, not the balance assignment: a gain over a non-terminating unit cost \
         ($10 / 2.3 ABC) comes out a 21-place hair off hledger's exact $-15; the same entry \
         with the disposal written out (`-2.3 ABC = 0 ABC`) does too",
    ),
    ("lots-dispose-66", CONVERSIONS),
];

/// Refused fixtures Ledgeline also flags, in other words than hledger's:
/// stem → why. Each must still differ (the test says when one matches).
const MESSAGE_DIFFERS: &[(&str, &str)] = &[];

/// How [`error_parity`] says the refusal matched but the words did not.
const MESSAGE_DIFFERS_MARK: &str = "refused, in other words";

fn lots_dir() -> PathBuf {
    common::fixtures_dir()
        .join("corpus")
        .join("hledger2")
        .join("lots")
}

fn journals() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(lots_dir())
        .expect("lots corpus")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "journal"))
        .collect();
    paths.sort();
    paths
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .expect("stem")
        .to_string_lossy()
        .into_owned()
}

/// The journal as Ledgeline serves it.
fn served(path: &Path) -> Result<Journal, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let source = path
        .strip_prefix(common::fixtures_dir().parent().expect("repo root"))
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    let raw = parse_journal(&text, &source).map_err(|e| format!("parse error: {e}"))?;
    Ok(lots::apply_journal(&raw))
}

/// Semantic JSON diff. hledger's `NaturalPrecision` (`asprecision: null`)
/// means "every digit": it matches the quantity's own places.
fn diff(path: &str, expected: &Value, actual: &Value, places: Option<u64>) -> Result<(), String> {
    match (expected, actual) {
        (Value::Object(e), Value::Object(a)) => {
            let places = e
                .get("aquantity")
                .and_then(|q| q.get("decimalPlaces"))
                .and_then(Value::as_u64)
                .or(places);
            for (key, value) in e {
                if key == "sourceName" || key == "floatingPoint" || key == "ptype" {
                    continue;
                }
                let Some(other) = a.get(key) else {
                    return Err(format!("{path}.{key}: missing"));
                };
                // hledger shows a decimal mark it leaves unset (JSON null)
                // as `.`, and Ledgeline may state that `.`: its parser
                // balances a lot entry at cost before lot tracking rebalances
                // it, and the legs it inferred gave the commodity a second
                // amount. A cost or lot basis lot tracking writes may lack a
                // mark hledger states: hledger styles it with the
                // commodity's style settled after balancing, Ledgeline before.
                if key == "asdecimalmark"
                    && (value.is_null() || (other.is_null() && path.contains(".acost")))
                {
                    continue;
                }
                if key == "asprecision" && value.is_null() {
                    if other.as_u64() == places {
                        continue;
                    }
                    return Err(format!(
                        "{path}.{key}: expected natural ({places:?}), got {other}"
                    ));
                }
                diff(&format!("{path}.{key}"), value, other, places)?;
            }
            Ok(())
        }
        (Value::Array(e), Value::Array(a)) => {
            if e.len() != a.len() {
                return Err(format!(
                    "{path}: expected {} items, got {}\n  expected {}\n  actual   {}",
                    e.len(),
                    a.len(),
                    summarise(expected),
                    summarise(actual)
                ));
            }
            for (i, (x, y)) in e.iter().zip(a).enumerate() {
                diff(&format!("{path}[{i}]"), x, y, places)?;
            }
            Ok(())
        }
        _ if expected == actual => Ok(()),
        _ => Err(format!("{path}: expected {expected}, got {actual}")),
    }
}

/// A compact rendering of a JSON value for messages.
fn summarise(value: &Value) -> String {
    let text = value.to_string();
    if text.len() > 600 {
        format!("{}…", &text[..600])
    } else {
        text
    }
}

/// `print -O json` parity.
fn print_parity(path: &Path, journal: &Journal) -> Result<(), String> {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(path.with_extension("print-2.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let actual = wire::journal_to_value(journal).map_err(|e| e.to_string())?;
    diff("$", &golden, &actual, None)
}

/// Each account's net balance by commodity, lot subaccounts included, zero
/// balances dropped.
type Balances = BTreeMap<String, BTreeMap<String, Dec>>;

fn add(balances: &mut Balances, account: &str, commodity: &str, quantity: Dec) {
    let entry = balances
        .entry(account.to_string())
        .or_default()
        .entry(commodity.to_string())
        .or_insert_with(Dec::zero);
    *entry = entry.add(quantity).expect("no overflow");
}

fn nonzero(balances: Balances) -> Balances {
    balances
        .into_iter()
        .map(|(account, amounts)| {
            (
                account,
                amounts
                    .into_iter()
                    .filter(|(_, q)| !q.is_zero())
                    .collect::<BTreeMap<_, _>>(),
            )
        })
        .filter(|(_, amounts)| !amounts.is_empty())
        .collect()
}

/// `bal --lots` parity.
fn lots_parity(path: &Path, journal: &Journal) -> Result<(), String> {
    let golden: Value = serde_json::from_str(
        &std::fs::read_to_string(path.with_extension("lots-2.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut expected = Balances::new();
    for row in golden.as_array().into_iter().flatten() {
        let account = row[0].as_str().unwrap_or_default();
        for amount in row[1].as_array().into_iter().flatten() {
            let quantity = Dec::new(
                i128::from(amount[1].as_i64().unwrap_or_default()),
                u32::try_from(amount[2].as_u64().unwrap_or_default()).unwrap_or_default(),
            );
            add(
                &mut expected,
                account,
                amount[0].as_str().unwrap_or_default(),
                quantity,
            );
        }
    }
    let mut actual = Balances::new();
    for posting in journal.transactions.iter().flat_map(|t| &t.postings) {
        match posting
            .lot
            .as_deref()
            .filter(|lot| !lot.fragments.is_empty())
        {
            Some(lot) => {
                for fragment in &lot.fragments {
                    add(
                        &mut actual,
                        &fragment.account,
                        &fragment.amount.commodity.0,
                        fragment.amount.quantity,
                    );
                }
            }
            None => {
                for amount in &posting.amounts {
                    add(
                        &mut actual,
                        &posting.account.0,
                        &amount.commodity.0,
                        amount.quantity,
                    );
                }
            }
        }
    }
    // `bal` hides a balance that displays as zero at the commodity's
    // precision (a sub-cent gain, say).
    let mut precision: BTreeMap<String, u32> = BTreeMap::new();
    for amount in journal
        .transactions
        .iter()
        .flat_map(|t| &t.postings)
        .filter(|p| p.generated.is_none())
        .flat_map(|p| &p.amounts)
    {
        let entry = precision.entry(amount.commodity.0.clone()).or_insert(0);
        *entry = (*entry).max(amount.style.precision);
    }
    for amounts in actual.values_mut() {
        for (commodity, quantity) in amounts.iter_mut() {
            let places = precision.get(commodity).copied().unwrap_or(quantity.places);
            if quantity.rounded_even(places).is_zero() {
                *quantity = Dec::zero();
            }
            // hledger's JSON keeps ten places.
            *quantity = quantity.rounded_even(10);
        }
    }
    let (expected, actual) = (nonzero(expected), nonzero(actual));
    if expected == actual {
        return Ok(());
    }
    let show = |b: &Balances| {
        b.iter()
            .map(|(account, amounts)| {
                let amounts: Vec<String> = amounts
                    .iter()
                    .map(|(c, q)| {
                        format!(
                            "{} {c}",
                            q.normalized().mantissa as f64
                                / 10f64.powi(q.normalized().places as i32)
                        )
                    })
                    .collect();
                format!("{account}={}", amounts.join("+"))
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    Err(format!(
        "bal --lots differs\n  expected {}\n  actual   {}",
        show(&expected),
        show(&actual)
    ))
}

/// The number in one of hledger's display strings (`"$1,980.78"`, `"2,25
/// €"`), read as an amount in the journal it came from (so its commodity
/// styles decide the decimal mark); `None` for a null one.
fn shown_number(value: &Value, journal: &Journal) -> Option<Dec> {
    let text = value.as_str()?;
    let styles = ledgeline_core::parse::JournalStyles::of(journal);
    let entry = format!("2000-01-01\n    a  {text}\n    b\n");
    let parsed = ledgeline_core::parse::parse_journal_under(&entry, "shown", &styles).ok()?;
    parsed
        .transactions
        .first()?
        .postings
        .first()?
        .amounts
        .first()
        .map(|amount| amount.quantity)
}

/// `holdings --lots` parity: each held lot's units, unit cost, total cost and
/// realised gain, at hledger's display precision.
fn holdings_parity(path: &Path, journal: &Journal) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path.with_extension("holdings-2.json")) else {
        return Ok(());
    };
    let golden: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let rows = golden.as_array().cloned().unwrap_or_default();
    let held = lots::holdings::held_lots(journal, "2099-12-31").map_err(|e| e.to_string())?;
    let close = |shown: Option<Dec>, ours: Option<Dec>| match (shown, ours) {
        (None, None) => true,
        (Some(shown), Some(ours)) => ours.rounded_even(shown.places) == shown,
        (Some(shown), None) => shown.is_zero(),
        (None, Some(_)) => false,
    };
    let mut problems = Vec::new();
    for row in &rows {
        let account = row[0].as_str().unwrap_or_default();
        let units = Dec::new(
            i128::from(row[2].as_i64().unwrap_or_default()),
            u32::try_from(row[3].as_u64().unwrap_or_default()).unwrap_or_default(),
        );
        let Some(lot) = held.iter().find(|lot| lot.lot_account == account) else {
            problems.push(format!("{account}: not held"));
            continue;
        };
        if lot.units != units {
            problems.push(format!(
                "{account}: units {} vs {:?}",
                units.floating_point(),
                lot.units
            ));
        }
        if !close(shown_number(&row[4], journal), Some(lot.unit_cost.quantity)) {
            problems.push(format!(
                "{account}: unit cost {} vs {:?}",
                row[4], lot.unit_cost.quantity
            ));
        }
        if !close(shown_number(&row[5], journal), Some(lot.cost)) {
            problems.push(format!(
                "{account}: total cost {} vs {:?}",
                row[5], lot.cost
            ));
        }
        if !close(
            shown_number(&row[6], journal),
            lot.realised.as_ref().map(|gain| gain.quantity),
        ) {
            problems.push(format!(
                "{account}: realised {} vs {:?}",
                row[6], lot.realised
            ));
        }
    }
    if held.len() != rows.len() {
        problems.push(format!(
            "{} lots held, hledger shows {}",
            held.len(),
            rows.len()
        ));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!("holdings --lots differs: {}", problems.join("; ")))
    }
}

/// A refused journal: Ledgeline must refuse it too (a parse error, for a
/// syntax error), or open it with an error diagnostic (a `lots` or
/// `strict-syntax` finding, or an unbalanced entry) whose first line
/// hledger's message contains. A refusal whose wording differs is listed in
/// [`MESSAGE_DIFFERS`].
fn error_parity(path: &Path) -> Result<(), String> {
    let expected =
        std::fs::read_to_string(path.with_extension("error-2.txt")).map_err(|e| e.to_string())?;
    let journal = match served(path) {
        Ok(journal) => journal,
        // Both refuse the book (a lot annotation hledger 2 can't parse either).
        Err(_) => return Ok(()),
    };
    let lot_findings: Vec<&str> = journal
        .findings
        .iter()
        .filter(|f| matches!(f.kind, FindingKind::Lots | FindingKind::Strict))
        .map(|f| f.message.as_str())
        .collect();
    let unbalanced = ledgeline_core::parse::check_transaction_balances(&journal)
        .map(|list| list.iter().map(|u| u.message()).collect::<Vec<_>>())
        .unwrap_or_default();
    let mut messages: Vec<String> = lot_findings.iter().map(|m| m.to_string()).collect();
    messages.extend(unbalanced);
    if messages.is_empty() {
        return Err(format!(
            "hledger refuses it, Ledgeline reports nothing; hledger: {}",
            expected
                .lines()
                .filter(|l| !l.starts_with(' ') && !l.contains('|'))
                .take(3)
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    let first_line = |m: &str| m.lines().next().unwrap_or_default().trim().to_string();
    if messages.iter().any(|m| expected.contains(&first_line(m))) {
        Ok(())
    } else {
        Err(format!(
            "{MESSAGE_DIFFERS_MARK}\n  hledger: {}\n  ours:    {}",
            expected
                .lines()
                .filter(|l| !l.trim().is_empty() && !l.contains('|') && !l.ends_with(':'))
                .take(2)
                .collect::<Vec<_>>()
                .join(" / "),
            messages
                .iter()
                .map(|m| first_line(m))
                .collect::<Vec<_>>()
                .join(" / ")
        ))
    }
}

fn case(path: &Path) -> Result<(), String> {
    if path.with_extension("error-2.txt").exists() {
        return error_parity(path);
    }
    let journal = served(path)?;
    let lot_findings: Vec<&str> = journal
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::Lots)
        .map(|f| f.message.as_str())
        .collect();
    if let Some(first) = lot_findings.first() {
        return Err(format!("hledger accepts it; Ledgeline reports: {first}"));
    }
    // hledger checks it clean: no unbalanced entry, no failing assertion.
    let diagnostics = wire::journal_to_diagnostics(&journal);
    if let Some(first) = diagnostics.first() {
        return Err(format!(
            "hledger accepts it; Ledgeline diagnoses: {}",
            serde_json::to_string(first).unwrap_or_default()
        ));
    }
    print_parity(path, &journal)?;
    lots_parity(path, &journal)?;
    holdings_parity(path, &journal)
}

#[test]
fn lots_corpus_matches_hledger2() {
    let only = std::env::var("LOTS_ONLY").ok();
    let mut passed = 0;
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    for path in journals() {
        let stem = stem(&path);
        if only.as_deref().is_some_and(|o| !stem.contains(o)) {
            continue;
        }
        let known = DIVERGENCES
            .iter()
            .chain(MESSAGE_DIFFERS)
            .find(|(name, _)| *name == stem)
            .map(|(_, why)| *why);
        match (known, case(&path)) {
            (None, Ok(())) => passed += 1,
            (None, Err(message)) => problems.push(format!("{stem}: {message}")),
            (Some(why), Err(message)) => notes.push(format!("{stem} [{why}] -> {message}")),
            (Some(why), Ok(())) => problems.push(format!(
                "{stem}: now matches hledger 2 — remove it from DIVERGENCES (was: {why})"
            )),
        }
    }
    println!(
        "lots corpus: {passed} match, {} known divergences",
        notes.len()
    );
    for note in &notes {
        println!("  DIVERGES {note}");
    }
    assert!(
        problems.is_empty(),
        "{} lot parity problems:\n  - {}",
        problems.len(),
        problems.join("\n  - ")
    );
}

/// Opt-in (`just hledger-checks`): the `hledger` on PATH, run live over every
/// accepted fixture, still prints what Ledgeline serves — so a stale golden
/// or a new hledger 2.x point release shows up here. hledger 1.x tracks no
/// lots and reads these books differently by design, so under it
/// the check says so and passes.
#[test]
fn the_live_hledger_agrees() {
    const OPT_IN: &str = "LEDGELINE_HLEDGER_LOTS_CHECK";
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipping: set {OPT_IN}=1 (or run `just hledger-checks`)");
        return;
    }
    let version = std::process::Command::new("hledger")
        .arg("--version")
        .output()
        .expect("hledger runs");
    let version = String::from_utf8_lossy(&version.stdout).to_string();
    if version.starts_with("hledger 1.") {
        eprintln!("skipping: {} tracks no lots", version.trim());
        return;
    }
    let mut compared = 0;
    let mut problems = Vec::new();
    for path in journals() {
        let stem = stem(&path);
        if path.with_extension("error-2.txt").exists()
            || DIVERGENCES.iter().any(|(name, _)| *name == stem)
        {
            continue;
        }
        let output = std::process::Command::new("hledger")
            .args(["--no-conf", "-f"])
            .arg(&path)
            .args(["print", "-O", "json"])
            .output()
            .expect("hledger runs");
        if !output.status.success() {
            problems.push(format!(
                "{stem}: hledger refuses it now: {}",
                String::from_utf8_lossy(&output.stderr)
                    .lines()
                    .next()
                    .unwrap_or_default()
            ));
            continue;
        }
        let live: Value = serde_json::from_slice(&output.stdout).expect("hledger prints JSON");
        let ours = served(&path)
            .and_then(|journal| wire::journal_to_value(&journal).map_err(|e| e.to_string()));
        match ours {
            Ok(ours) => {
                compared += 1;
                if let Err(message) = diff("$", &live, &ours, None) {
                    problems.push(format!("{stem}: {message}"));
                }
            }
            Err(message) => problems.push(format!("{stem}: {message}")),
        }
    }
    println!("live {}: {compared} lot fixtures compared", version.trim());
    assert!(compared > 300, "the corpus is where it should be");
    assert!(
        problems.is_empty(),
        "{} differ from the live hledger:\n  - {}",
        problems.len(),
        problems.join("\n  - ")
    );
}
