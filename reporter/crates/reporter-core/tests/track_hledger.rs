//! Every kind's entry, and both kinds of goal, read back by hledger 2.0.
//!
//! The invented books in `tests/fixtures/track/` are copied to a scratch
//! folder; one entry of each kind is logged through `track::log` (which
//! already re-parses natively before writing), goals are set through
//! `track::set_goal`, and hledger must read the result with the values
//! asked for: `bal` per tracker, `bal --budget` for the goals, `check`.
//!
//! Gated on `LEDGELINE_HLEDGER` (the binary to run), as the other hledger
//! tests are: `LEDGELINE_HLEDGER=$(command -v hledger) cargo test -p
//! ledgeline-reporter-core --test track_hledger`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::model::PeriodExpr;
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use reporter_core::render::dates::Day;
use reporter_core::track::goals::goals;
use reporter_core::track::summary::card;
use reporter_core::track::{
    EntryAt, FullEntry, GoalPeriod, LogOptions, LogRequest, Outside, Row, Templates, Trackers,
    Value, declare_commodity, log, log_full, mark_template, missing_commodity, set_goal,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/track")
}

fn hledger() -> Option<String> {
    let path = std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|v| !v.is_empty());
    if path.is_none() {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
    }
    path
}

fn copy_books() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("scratch folder");
    for entry in std::fs::read_dir(fixtures()).expect("fixtures") {
        let entry = entry.expect("entry");
        std::fs::copy(entry.path(), dir.path().join(entry.file_name())).expect("copied");
    }
    dir
}

fn run(hledger: &str, dir: &Path, args: &[&str]) -> String {
    let output = Command::new(hledger)
        .current_dir(dir)
        .args(["--no-conf", "-f", "main.journal"])
        .args(args)
        .env_remove("LEDGER_FILE")
        .output()
        .expect("hledger runs");
    assert!(
        output.status.success(),
        "hledger {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("utf8")
}

/// `account → balance` from `bal -N -O csv` (one line per commodity joined
/// by `, ` as hledger prints a mixed amount in one cell).
fn balances(hledger: &str, dir: &Path) -> Vec<(String, String)> {
    run(hledger, dir, &["bal", "-N", "-O", "csv"])
        .lines()
        .skip(1)
        .filter_map(|line| {
            let mut cells = line.split("\",\"");
            let account = cells.next()?.trim_matches('"').to_string();
            let balance = cells.next()?.trim_matches('"').to_string();
            Some((account, balance))
        })
        .collect()
}

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("number")
}

fn entry(tracker: &str, value: Value, date: &str) -> LogRequest {
    LogRequest {
        tracker: tracker.into(),
        value,
        date: date.into(),
        tags: Vec::new(),
        note: String::new(),
    }
}

#[test]
fn every_kind_reads_back_in_hledger() {
    let Some(hledger) = hledger() else { return };
    let dir = copy_books();
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(dir.path()));
    let main = VaultPath::new("main.journal").expect("path");
    let options = LogOptions::default();
    let entries = [
        LogRequest {
            tags: vec![("type".into(), "trail".into())],
            note: "long run".into(),
            ..entry("run", Value::Number(dec("4.2")), "2026-12-06")
        },
        entry("weight", Value::Number(dec("179.0")), "2026-12-06"),
        entry("floss", Value::Check, "2026-12-06"),
        entry("mood", Value::Number(dec("4")), "2026-12-06"),
        LogRequest {
            note: "Corner cafe".into(),
            ..entry("coffee", Value::Number(dec("4.50")), "2026-12-06")
        },
        entry("writing", Value::Number(dec("1.25")), "2026-12-06"),
        entry("stretch", Value::Check, "2026-12-06"),
        entry(
            "code",
            Value::Span {
                start: 13 * 3600,
                end: 14 * 3600 + 15 * 60,
            },
            "2026-12-06",
        ),
        entry("code", Value::Number(dec("0.5")), "2026-12-07"),
    ];
    for request in &entries {
        log(Arc::clone(&vault), &main, request, &options)
            .unwrap_or_else(|error| panic!("{request:?}: {error}"));
    }
    run(&hledger, dir.path(), &["check"]);

    let got = balances(&hledger, dir.path());
    let balance = |account: &str| -> &str {
        got.iter().find(|(a, _)| a == account).map_or_else(
            || panic!("{account} missing from {got:?}"),
            |(_, b)| b.as_str(),
        )
    };
    // 3.1 + 2.0 from the books, then 4.2.
    assert_eq!(balance("fitness:run"), "9.3 mi");
    // The assignment sets the level, whatever was before.
    assert_eq!(balance("body:weight"), "179.0 lb");
    assert_eq!(balance("habits:floss"), "2.00");
    assert_eq!(balance("mood"), "4 pts");
    assert_eq!(balance("expenses:coffee"), "$4.50");
    assert_eq!(balance("assets:cash"), "$95.50");
    // 45m from the books, then 1.25 h in the timedot file.
    assert_eq!(balance("projects:writing"), "2.00");
    // Two dots, then a check (1 h) in the timedot file.
    assert_eq!(balance("habits:stretch"), "1.50");
    // 1.5 h + a 1.25 h session in the timeclock file + 0.5 h in the journal.
    assert_eq!(balance("projects:code"), "3.25h");

    // The tags and the note are where queries find them.
    let trail = run(
        &hledger,
        dir.path(),
        &[
            "reg",
            "fitness:run",
            "tag:type=trail",
            "desc:long run",
            "-O",
            "csv",
        ],
    );
    assert!(trail.contains("4.2 mi"), "{trail}");

    // The units no directive declared, declared on request: hledger then
    // finds none undeclared, and the values hold (shown in the declared
    // places).
    let parsed = ledgeline_core::parse::parse_journal_in(&*vault, &main, &Default::default())
        .expect("parses natively");
    let mut missing: Vec<String> = Trackers::read(&parsed.journal)
        .list
        .iter()
        .filter_map(|t| missing_commodity(&parsed, t.unit.as_deref()))
        .collect();
    missing.sort();
    missing.dedup();
    assert_eq!(missing, ["$", "h", "pts"]);
    // hledger agrees, bare numbers aside: hledger lists the empty commodity
    // (here, from the timedot hours) and `check commodities` flags it, but
    // trackers count in plain numbers, so Reporter never asks to declare it.
    let undeclared = |dir: &Path| -> Vec<String> {
        let mut list: Vec<String> = run(&hledger, dir, &["commodities", "--undeclared"])
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        list.sort();
        list
    };
    assert_eq!(undeclared(dir.path()), missing);
    for unit in &missing {
        declare_commodity(Arc::clone(&vault), &main, unit, None, Outside::Refuse)
            .unwrap_or_else(|error| panic!("{unit}: {error}"));
    }
    assert!(undeclared(dir.path()).is_empty());
    let got = balances(&hledger, dir.path());
    for (account, balance) in [
        ("mood", "4.0 pts"),
        ("expenses:coffee", "$4.50"),
        ("assets:cash", "$95.50"),
        ("fitness:run", "9.3 mi"),
    ] {
        assert!(
            got.iter().any(|(a, b)| a == account && b == balance),
            "{account} {balance} in {got:?}"
        );
    }

    // The trackers still read the same after the writes.
    let journal = ledgeline_core::parse::parse_journal_in(&*vault, &main, &Default::default())
        .expect("parses natively")
        .journal;
    let trackers = Trackers::read(&journal);
    assert_eq!(trackers.list.len(), 9, "{:#?}", trackers.list);
}

#[test]
fn goals_are_hledger_budgets() {
    let Some(hledger) = hledger() else { return };
    let dir = copy_books();
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(dir.path()));
    let main = VaultPath::new("main.journal").expect("path");
    let goal = |tracker: &str, period: GoalPeriod, quantity: &str| {
        set_goal(
            Arc::clone(&vault),
            &main,
            tracker,
            period,
            Some(dec(quantity)),
            Outside::WriteThrough,
        )
        .unwrap_or_else(|error| panic!("{tracker}: {error}"))
    };
    goal("run", GoalPeriod::Every(PeriodExpr::Weekly), "25");
    let monthly = goal("run", GoalPeriod::Every(PeriodExpr::Monthly), "90");
    assert!(
        monthly
            .warning
            .is_some_and(|w| w.contains("weekly 25 mi + monthly 90 mi")),
        "the stacking is said"
    );
    goal("floss", GoalPeriod::Weekdays, "1");
    let budget = run(
        &hledger,
        dir.path(),
        &[
            "bal",
            "--budget=",
            "-W",
            "-b",
            "2026-11-30",
            "-e",
            "2026-12-07",
            "-O",
            "csv",
            "fitness:run",
            "habits:floss",
        ],
    );
    // Week 49 (Mon 2026-11-30): 5.1 mi run against the weekly 25; one floss
    // against 1 a weekday, five a week (weekends are rest days).
    assert!(
        budget.contains("\"fitness:run\",\"5.1 mi\",\"25.0 mi\""),
        "{budget}"
    );
    assert!(
        budget.contains("\"habits:floss\",\"1.00\",\"5.00\""),
        "{budget}"
    );
    let monthly = run(
        &hledger,
        dir.path(),
        &[
            "bal",
            "--budget",
            "-M",
            "-b",
            "2026-12-01",
            "-e",
            "2027-01-01",
            "-O",
            "csv",
            "fitness:run",
        ],
    );
    // hledger adds every rule's goal for the account: the monthly 90 plus
    // four weekly 25s starting in December.
    assert!(
        monthly.contains("\"fitness:run\",\"5.1 mi\",\"190.0 mi\""),
        "{monthly}"
    );
    run(&hledger, dir.path(), &["check"]);
}

/// A streak judges each week by the budget hledger gives that week, with
/// goals that start, meet in the middle of a week (hledger adds them there),
/// and follow each other.
#[test]
fn a_streak_counts_the_weeks_hledgers_budget_says_were_met() {
    let Some(hledger) = hledger() else { return };
    let dir = tempfile::tempdir().expect("scratch folder");
    let rules = "account run  ; track: sum\n\n\
                 ~ weekly from 2026-06-01 to 2026-08-19\n    (run)  5\n\n\
                 ~ weekly from 2026-08-19 to 2026-10-05\n    (run)  10\n\n\
                 ~ weekly from 2026-10-05\n    (run)  8\n\n";
    let first = Day::parse("2026-06-01").expect("a date");
    let runs: Vec<String> = [6, 6, 4, 5, 9, 10, 14, 16, 8]
        .iter()
        .cycle()
        .take(28)
        .zip((2..).step_by(7))
        .map(|(miles, day)| format!("{}\n    (run)  {miles}\n", first.plus(day).iso()))
        .collect();
    let books = |weeks: usize| format!("{rules}{}", runs[..weeks].concat());
    std::fs::write(dir.path().join("main.journal"), books(runs.len())).expect("written");
    let budget = run(
        &hledger,
        dir.path(),
        &[
            "bal",
            "--budget",
            "-W",
            "-O",
            "csv",
            "-b",
            "2026-06-01",
            "-e",
            "2026-12-14",
        ],
    );
    let cells: Vec<u32> = budget
        .lines()
        .nth(1)
        .expect("the account's row")
        .split(',')
        .skip(1)
        .map(|cell| cell.trim_matches('"').parse().expect("a number"))
        .collect();
    let met: Vec<bool> = cells.chunks(2).map(|week| week[0] >= week[1]).collect();
    assert_eq!(met.len(), runs.len(), "{budget}");
    assert!(
        budget.contains("\"15\""),
        "a week with both goals: {budget}"
    );

    for weeks in 1..=met.len() {
        // On the Monday after, before that week's run.
        let monday = first.plus(i64::try_from(weeks).expect("small") * 7).iso();
        let journal =
            ledgeline_core::parse::parse_journal(&books(weeks), "main.journal").expect("parses");
        let trackers = Trackers::read(&journal);
        let tracker = trackers.get("run").expect("a tracker");
        let streak = card(&journal, tracker, &goals(&journal, tracker), &monday)
            .and_then(|card| card.streak)
            .expect("a streak");
        let run = met[..weeks].iter().rev().take_while(|met| **met).count();
        assert_eq!(streak.current, run, "{monday}: {budget}");
    }
}

/// A full entry's rows: virtual sums, a level, real rows balanced
/// by an empty one, and a template, as hledger reads them.
#[test]
fn full_entries_and_templates_read_back_in_hledger() {
    let Some(hledger) = hledger() else { return };
    let dir = copy_books();
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(dir.path()));
    let main = VaultPath::new("main.journal").expect("path");
    let options = LogOptions::default();
    let row = |account: &str, amount: Option<&str>, commodity: &str| Row {
        account: account.into(),
        amount: amount.map(dec),
        commodity: Some(commodity.into()).filter(|c: &String| !c.is_empty()),
        ..Row::default()
    };
    let lift = FullEntry {
        date: "2026-12-06".into(),
        description: "Lift".into(),
        tags: vec![("session".into(), "A".into())],
        rows: vec![
            row("fitness:lift:squat:reps", Some("15"), "rep"),
            Row {
                comment: "3x5".into(),
                ..row("fitness:lift:squat:volume", Some("3375"), "lb")
            },
            Row {
                level: true,
                ..row("fitness:lift:squat:weight", Some("225"), "lb")
            },
        ],
        save_as: Some("Lift".into()),
        ..FullEntry::default()
    };
    let book = FullEntry {
        date: "2026-12-07".into(),
        description: "The Dispossessed".into(),
        tags: vec![("format".into(), "audio".into())],
        note: "reread".into(),
        rows: vec![
            row("reading:books", Some("1"), "book"),
            row("reading:minutes", Some("540"), "min"),
            Row {
                real: true,
                ..row("expenses:coffee", Some("4.50"), "$")
            },
            Row {
                real: true,
                ..row("assets:cash", None, "")
            },
        ],
        ..FullEntry::default()
    };
    for entry in [&lift, &book] {
        log_full(Arc::clone(&vault), &main, entry, None, &options)
            .unwrap_or_else(|error| panic!("{entry:?}: {error}"));
    }
    // A second session from the template, then the earlier book made one.
    let next = FullEntry {
        date: "2026-12-08".into(),
        save_as: None,
        rows: vec![
            row("fitness:lift:squat:reps", Some("15"), "rep"),
            row("fitness:lift:squat:volume", Some("3450"), "lb"),
            Row {
                level: true,
                ..row("fitness:lift:squat:weight", Some("230"), "lb")
            },
        ],
        ..lift.clone()
    };
    log_full(Arc::clone(&vault), &main, &next, Some("Lift"), &options).expect("from the template");
    let parsed = ledgeline_core::parse::parse_journal_in(&*vault, &main, &Default::default())
        .expect("parses natively");
    let dispossessed = parsed
        .journal
        .transactions
        .iter()
        .find(|t| t.description == "The Dispossessed")
        .expect("written");
    let at = EntryAt {
        file: vault
            .vault_path(&dispossessed.source_file)
            .expect("in the folder"),
        line: dispossessed.source_span.0.line,
        date: dispossessed.date.clone(),
        description: Some(dispossessed.description.clone()),
    };
    mark_template(Arc::clone(&vault), &main, &at, "Book", Outside::Refuse).expect("marked");
    run(&hledger, dir.path(), &["check"]);

    let got = balances(&hledger, dir.path());
    let balance = |account: &str| -> &str {
        got.iter().find(|(a, _)| a == account).map_or_else(
            || panic!("{account} missing from {got:?}"),
            |(_, b)| b.as_str(),
        )
    };
    assert_eq!(balance("fitness:lift:squat:reps"), "30 rep");
    assert_eq!(
        balance("fitness:lift:squat:volume"),
        "6825.0 lb",
        "shown in the declared places"
    );
    assert_eq!(balance("fitness:lift:squat:weight"), "230.0 lb");
    assert_eq!(balance("reading:books"), "1 book");
    assert_eq!(balance("reading:minutes"), "540 min");
    assert_eq!(balance("assets:cash"), "$95.50");

    // hledger finds both templates by their tag, and the entry made from one
    // doesn't carry it.
    let tagged = run(
        &hledger,
        dir.path(),
        &["print", "tag:template", "-O", "csv"],
    );
    assert!(
        tagged.contains("Lift") && tagged.contains("The Dispossessed"),
        "{tagged}"
    );
    let lifts = run(
        &hledger,
        dir.path(),
        &["reg", "desc:Lift", "tag:template", "-O", "csv"],
    );
    assert!(!lifts.contains("2026-12-08"), "{lifts}");
    let parsed = ledgeline_core::parse::parse_journal_in(&*vault, &main, &Default::default())
        .expect("parses natively");
    let names: Vec<String> = Templates::read(&parsed.journal)
        .list
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["Book", "Lift"]);
}
