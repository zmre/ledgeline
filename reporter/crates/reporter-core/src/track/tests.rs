//! The Track core over an in-memory vault: trackers (declared, inherited,
//! inferred), every kind's entry as written, the target-file order, goals,
//! the tag index and "save as tracker". The same entries are checked
//! against hledger 2.0 in `tests/track_hledger.rs`.

use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::model::PeriodExpr;
use ledgeline_core::parse::parse_journal_in;
use ledgeline_core::vault::{MemVault, Vault, VaultPath};

use super::goals::goals;
use super::summary::recent;
use super::*;

/// Invented books (`tests/fixtures/track/`, shared with the hledger and CLI
/// tests): declared trackers, inferred ones, money, a timedot and a
/// timeclock file, a separate log file and a goals file.
const MAIN: &str = include_str!("../../tests/fixtures/track/main.journal");

const LOG: &str = include_str!("../../tests/fixtures/track/log.journal");

const TIMEDOT: &str = include_str!("../../tests/fixtures/track/time.timedot");

const TIMECLOCK: &str = include_str!("../../tests/fixtures/track/clock.timeclock");

const GOALS: &str = include_str!("../../tests/fixtures/track/goals.journal");

fn vault() -> Arc<MemVault> {
    Arc::new(
        MemVault::with_root("/books")
            .with_file("main.journal", MAIN)
            .with_file("log.journal", LOG)
            .with_file("time.timedot", TIMEDOT)
            .with_file("clock.timeclock", TIMECLOCK)
            .with_file("goals.journal", GOALS),
    )
}

fn path(name: &str) -> VaultPath {
    VaultPath::new(name).expect("path")
}

fn main_path() -> VaultPath {
    path("main.journal")
}

fn read(vault: &MemVault, name: &str) -> String {
    String::from_utf8(vault.read(&path(name)).expect("read")).expect("utf8")
}

fn parsed(vault: &MemVault) -> ledgeline_core::Journal {
    parse_journal_in(vault, &main_path(), &Default::default())
        .expect("parses")
        .journal
}

fn trackers(vault: &MemVault) -> Trackers {
    Trackers::read(&parsed(vault))
}

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("number")
}

fn request(tracker: &str, value: Value, date: &str) -> LogRequest {
    LogRequest {
        tracker: tracker.to_string(),
        value,
        date: date.to_string(),
        tags: Vec::new(),
        note: String::new(),
    }
}

fn log_it(vault: &Arc<MemVault>, request: &LogRequest) -> Result<Logged, TrackError> {
    let shared: Arc<dyn Vault> = vault.clone();
    log(shared, &main_path(), request, &LogOptions::default())
}

// ---------------------------------------------------------------------------
// Trackers
// ---------------------------------------------------------------------------

#[test]
fn a_tag_listed_twice_is_offered_once() {
    let vault = Arc::new(MemVault::with_root("/books").with_file(
        "main.journal",
        "account mood  ; track: score, tags: when mood when\n",
    ));
    let trackers = trackers(&vault);
    let mood = trackers.get("mood").expect("mood");
    assert_eq!(mood.chips, ["when", "mood"]);
}

/// The unit `account` counts in, and full entry's for it, in `text`.
fn units(text: &str, account: &str) -> (Option<String>, Option<String>) {
    let journal = parsed(&MemVault::new().with_file("main.journal", text));
    let tracker = Trackers::read(&journal)
        .get(account)
        .map(|t| t.unit.clone())
        .expect("a tracker");
    let entry = entry_accounts(&journal)
        .into_iter()
        .find(|a| a.account == account)
        .expect("an account");
    (tracker, entry.unit)
}

#[test]
fn a_tagged_check_takes_no_unit_from_its_entries_or_its_siblings() {
    let none = (None, None);
    let glasses = (Some("glasses".to_string()), Some("glasses".to_string()));
    let past = "\n2026-12-25\n    (habits:vitamins)  1\n\
                2026-12-26\n    (habits:vitamins)  1 glasses\n";
    let with = |accounts: &str| units(&format!("{accounts}{past}"), "habits:vitamins");
    assert_eq!(with("account habits:vitamins  ; track: check\n"), none);
    assert_eq!(
        with("account habits  ; unit: glasses\naccount habits:vitamins  ; track: check\n"),
        none,
        "a unit from above is about the others"
    );
    assert_eq!(
        with("account habits:vitamins  ; track: check, unit: glasses\n"),
        glasses
    );
    assert_eq!(
        with("account habits  ; track: check, unit: glasses\n"),
        glasses,
        "the unit comes with the kind"
    );
    // Untagged, the entries are all there is to go by.
    assert_eq!(with(""), glasses);
}

#[test]
fn a_check_with_old_units_counts_them_all_and_writes_a_bare_one() {
    let vault = Arc::new(MemVault::new().with_file(
        "main.journal",
        "account habits:vitamins  ; track: check\n\n~ weekly\n    (habits:vitamins)  5 glasses\n\n\
         2026-12-07\n    (habits:vitamins)  1 glasses\n",
    ));
    log_it(
        &vault,
        &request("habits:vitamins", Value::Check, "2026-12-08"),
    )
    .expect("logs");
    assert!(
        read(&vault, "main.journal").ends_with("2026-12-08\n    (habits:vitamins)  1\n"),
        "{}",
        read(&vault, "main.journal")
    );
    let journal = parsed(&vault);
    let trackers = Trackers::read(&journal);
    let vitamins = trackers.get("habits:vitamins").expect("vitamins");
    let card = summary::card(&journal, vitamins, &goals(&journal, vitamins), "2026-12-08")
        .expect("a card");
    assert_eq!((card.value, card.goal), (Some(dec("2")), Some(dec("5"))));
}

#[test]
fn declared_inherited_and_inferred_trackers() {
    let vault = vault();
    let trackers = trackers(&vault);
    let kinds: Vec<(&str, Kind, &str)> = trackers
        .list
        .iter()
        .map(|t| (t.account.as_str(), t.kind, t.source.word()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("body:weight", Kind::Level, "declared"),
            ("expenses:coffee", Kind::Money, "declared"),
            ("fitness:run", Kind::Sum, "declared"),
            ("habits:floss", Kind::Check, "inferred"),
            ("habits:stretch", Kind::Check, "inferred"),
            ("log:pages", Kind::Sum, "inferred"),
            ("mood", Kind::Score, "declared"),
            ("projects:code", Kind::Duration, "inferred"),
            ("projects:writing", Kind::Duration, "declared"),
        ],
        "money (assets:cash, equity) and unused untagged accounts stay out"
    );
    assert!(trackers.warnings.is_empty(), "{:?}", trackers.warnings);

    let run = trackers.get("fitness:run").expect("run");
    assert_eq!(run.unit.as_deref(), Some("mi"));
    assert_eq!(
        run.better,
        Some(crate::render::Better::Up),
        "inherited per tag"
    );
    assert_eq!(run.chips, ["type", "route"]);
    assert_eq!(run.usage.postings, 2);
    assert_eq!(run.usage.first.as_deref(), Some("2026-12-01"));
    assert_eq!(run.usage.last.as_deref(), Some("2026-12-03"));

    let weight = trackers.get("body:weight").expect("weight");
    assert_eq!(weight.target, Some(dec("175")));
    assert_eq!(
        trackers.get("mood").and_then(|t| t.scale),
        Some(Scale {
            min: dec("1"),
            max: dec("5")
        })
    );
    assert_eq!(
        trackers
            .get("projects:code")
            .and_then(|t| t.unit.as_deref()),
        Some("h"),
        "timeclock hours"
    );
    assert_eq!(
        trackers.get("habits:floss").map(|t| &t.source),
        Some(&Source::Inferred(Evidence::AlwaysOne))
    );
    assert_eq!(
        trackers.get("habits:stretch").map(|t| &t.source),
        Some(&Source::Inferred(Evidence::TimeFile)),
        "always a dot"
    );
}

#[test]
fn level_inferred_from_assignments_and_subaccounts_inherit_track() {
    let journal = ledgeline_core::parse_journal(
        "account fitness  ; track: sum, unit: mi\n\n\
         2026-01-01\n    (fitness:bike:road)  4 mi\n\n\
         2026-01-02\n    (scale)  = 80 kg\n",
        "x.journal",
    )
    .expect("parses");
    let trackers = Trackers::read(&journal);
    let bike = trackers.get("fitness:bike:road").expect("inherited");
    assert_eq!(bike.kind, Kind::Sum);
    assert_eq!(
        bike.source,
        Source::Inherited {
            from: "fitness".into()
        }
    );
    assert_eq!(bike.unit.as_deref(), Some("mi"));
    let scale = trackers.get("scale").expect("inferred");
    assert_eq!(
        (scale.kind, &scale.source),
        (Kind::Level, &Source::Inferred(Evidence::Assertions))
    );
}

#[test]
fn a_tracker_counts_in_its_usual_commodity_and_names_the_others() {
    let journal = ledgeline_core::parse_journal(
        "D $1,000.00\n\n\
         account run  ; track: sum\naccount tips  ; track: sum\n\n\
         2026-01-01\n    (run)  4 mi\n\n\
         2026-01-02\n    (run)  5 mi\n\n\
         2026-01-03\n    (run)  10 km\n\n\
         2026-01-04\n    (tips)  $2\n\n\
         2026-01-05\n    (tips)  2 EUR\n\n\
         2026-01-06\n    (scale)  = 80 kg\n",
        "x.journal",
    )
    .expect("parses");
    let trackers = Trackers::read(&journal);
    let unit = |name: &str| trackers.get(name).and_then(|t| t.unit.clone());
    assert_eq!(
        unit("run").as_deref(),
        Some("mi"),
        "one later km run doesn't flip it"
    );
    assert_eq!(
        unit("tips").as_deref(),
        Some("$"),
        "a tie goes to the default commodity"
    );
    assert_eq!(
        unit("scale").as_deref(),
        Some("kg"),
        "assertions carry one too"
    );
    let messages: Vec<&str> = trackers
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("account run") && m.contains("km") && m.contains("counts mi")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("account tips") && m.contains("EUR")),
        "{messages:?}"
    );
    assert_eq!(messages.len(), 2, "{messages:?}");
}

#[test]
fn unreadable_tags_warn_and_are_ignored() {
    let journal = ledgeline_core::parse_journal(
        "account a  ; track: tally\naccount b  ; track: score, scale: five, better: sideways\n",
        "x.journal",
    )
    .expect("parses");
    let trackers = Trackers::read(&journal);
    assert!(trackers.get("a").is_none(), "no postings to infer from");
    let b = trackers.get("b").expect("b");
    assert_eq!((b.scale, b.better), (None, None));
    assert_eq!(trackers.warnings.len(), 3, "{:?}", trackers.warnings);
}

#[test]
fn find_by_name_alias_and_suffix() {
    let vault = vault();
    let trackers = trackers(&vault);
    assert_eq!(trackers.find("run").expect("leaf").account, "fitness:run");
    assert_eq!(
        trackers.find("FITNESS:RUN").expect("any case").account,
        "fitness:run"
    );
    assert_eq!(trackers.find("pages").expect("leaf").account, "log:pages");
    assert!(matches!(trackers.find("un"), Err(TrackError::Unknown(_))));
    assert!(matches!(
        trackers.find("writing").map(|t| t.kind),
        Ok(Kind::Duration)
    ));
}

// ---------------------------------------------------------------------------
// Entries, kind by kind
// ---------------------------------------------------------------------------

#[test]
fn sum_goes_after_its_latest_posting_with_tags_and_note() {
    let vault = vault();
    let mut req = request("run", Value::Number(dec("3.1")), "2026-12-02");
    req.tags = vec![("type".into(), "trail".into())];
    req.note = "hill loop".into();
    let logged = log_it(&vault, &req).expect("logged");
    assert_eq!(logged.target.file, path("log.journal"));
    assert_eq!(logged.target.why, entry::Why::LatestPosting);
    assert_eq!(
        logged.text,
        "2026-12-02 hill loop\n    (fitness:run)  3.1 mi  ; type:trail\n"
    );
    let log = read(&vault, "log.journal");
    assert!(
        log.contains(
            "    (body:weight)  = 181.0 lb\n\n2026-12-02 hill loop\n    (fitness:run)  3.1 mi  ; type:trail\n\n2026-12-03\n"
        ),
        "date-ordered in its file:\n{log}"
    );
    assert_eq!(read(&vault, "main.journal"), MAIN, "nothing else written");
}

/// Steps another app writes to a CSV file the journal includes, and one the
/// user adds: it can't go beside the latest, which is a row of that file.
#[test]
fn an_entry_never_goes_into_included_csv_data() {
    let main = "account health:steps  ; track: sum, unit: steps\n\ninclude steps.csv\n\n\
                2026-12-01\n    (health:steps)  10 steps\n";
    let csv = "2026-12-01,4000\n2026-12-03,5000\n";
    let vault = Arc::new(
        MemVault::with_root("/books")
            .with_file("main.journal", main)
            .with_file("steps.csv", csv)
            .with_file(
                "steps.csv.rules",
                "fields date, amount\naccount1 (health:steps)\ncurrency steps\n",
            ),
    );
    let logged = log_it(
        &vault,
        &request("steps", Value::Number(dec("300")), "2026-12-04"),
    )
    .expect("logged");
    assert_eq!(logged.target.file, main_path());
    assert_eq!(read(&vault, "steps.csv"), csv);
    assert!(read(&vault, "main.journal").contains("2026-12-04"));
    let journal = parsed(&vault);
    assert_eq!(journal.transactions.len(), 4);

    // The list says which entries came from the data, and by which rules.
    let trackers = Trackers::read(&journal);
    let from: Vec<_> = recent(&journal, trackers.get("health:steps").unwrap(), 10)
        .into_iter()
        .map(|entry| {
            let rules = entry
                .rules
                .and_then(|r| r.file_name().map(|n| n.to_owned()));
            (entry.date, rules)
        })
        .collect();
    let rules = Some("steps.csv.rules".into());
    assert_eq!(
        from,
        [
            ("2026-12-04".to_string(), None),
            ("2026-12-03".to_string(), rules.clone()),
            ("2026-12-01".to_string(), None),
            ("2026-12-01".to_string(), rules),
        ]
    );
}

#[test]
fn a_log_answers_the_bytes_it_read_and_wrote() {
    let vault = vault();
    let (log_before, timedot_before) = (read(&vault, "log.journal"), read(&vault, "time.timedot"));
    let logged = log_it(
        &vault,
        &request("run", Value::Number(dec("2")), "2026-12-02"),
    )
    .expect("logged");
    assert_eq!(logged.write.before, log_before.as_bytes());
    assert_eq!(logged.write.after, read(&vault, "log.journal").as_bytes());
    let (bytes, revision) = vault
        .read_pinned(&path("log.journal"), None)
        .expect("reads");
    assert_eq!(bytes, logged.write.after);
    assert!(
        revision
            .fingerprint
            .content_matches(&logged.write.revision.fingerprint)
    );

    let timed = log_it(
        &vault,
        &request("writing", Value::Number(dec("1")), "2026-12-02"),
    )
    .expect("timedot");
    assert_eq!(timed.write.before, timedot_before.as_bytes());
    assert_eq!(timed.write.after, read(&vault, "time.timedot").as_bytes());
}

#[test]
fn level_is_a_balance_assignment() {
    let vault = vault();
    let logged = log_it(
        &vault,
        &request("weight", Value::Number(dec("179.5")), "2026-12-06"),
    )
    .expect("logged");
    assert_eq!(logged.text, "2026-12-06\n    (body:weight)  = 179.5 lb\n");
    assert!(
        read(&vault, "log.journal")
            .ends_with("= 180.5 lb\n\n2026-12-06\n    (body:weight)  = 179.5 lb\n")
    );
}

#[test]
fn check_and_score_and_their_limits() {
    let vault = vault();
    let floss = log_it(&vault, &request("floss", Value::Check, "2026-12-04")).expect("check");
    assert_eq!(floss.text, "2026-12-04\n    (habits:floss)  1\n");
    let error = log_it(
        &vault,
        &request("floss", Value::Number(dec("2")), "2026-12-04"),
    )
    .expect_err("a check is 1");
    assert!(matches!(error, TrackError::Invalid(_)), "{error}");

    // mood has no posting and is declared in main: the main journal.
    let mood = log_it(
        &vault,
        &request("mood", Value::Number(dec("4")), "2026-12-04"),
    )
    .expect("score");
    assert_eq!(mood.target.file, main_path());
    assert_eq!(mood.target.why, entry::Why::Declaration);
    assert_eq!(mood.text, "2026-12-04\n    (mood)  4 pts\n");
    let error = log_it(
        &vault,
        &request("mood", Value::Number(dec("6")), "2026-12-04"),
    )
    .expect_err("out of scale");
    assert_eq!(error.to_string(), "mood scores from 1 to 5");
}

#[test]
fn money_is_balanced_with_its_from_leg() {
    let vault = vault();
    let mut req = request("coffee", Value::Number(dec("4.50")), "2026-12-04");
    req.note = "Corner cafe".into();
    let logged = log_it(&vault, &req).expect("money");
    assert_eq!(
        logged.text,
        "2026-12-04 Corner cafe\n    expenses:coffee  $4.50\n    assets:cash\n"
    );
    let journal = parsed(&vault);
    let cash: Vec<Dec> = journal
        .transactions
        .iter()
        .flat_map(|t| &t.postings)
        .filter(|p| p.account.0 == "assets:cash")
        .flat_map(|p| &p.amounts)
        .map(|a| a.quantity)
        .collect();
    assert_eq!(cash, [dec("100"), dec("-4.50")]);
}

#[test]
fn duration_goes_to_its_timedot_file() {
    let vault = vault();
    let mut req = request("writing", Value::Number(dec("0.75")), "2026-12-02");
    req.tags = vec![("project".into(), "novel".into())];
    let logged = log_it(&vault, &req).expect("timedot");
    assert_eq!(logged.target.file, path("time.timedot"));
    assert_eq!(logged.target.why, entry::Why::FileTag);
    assert_eq!(logged.target.format, Format::Timedot);
    assert!(logged.text.contains("projects:writing"), "{}", logged.text);
    assert!(logged.text.contains("45m"), "{}", logged.text);
    let journal = parsed(&vault);
    let on_the_2nd: Vec<Dec> = journal
        .time_transactions
        .iter()
        .filter(|t| t.date == "2026-12-02")
        .flat_map(|t| &t.postings)
        .filter(|p| p.account.0 == "projects:writing")
        .flat_map(|p| &p.amounts)
        .map(|a| a.quantity)
        .collect();
    assert_eq!(on_the_2nd, [dec("0.75")]);
}

#[test]
fn a_timedot_check_and_a_timeclock_session() {
    let vault = vault();
    let stretch =
        log_it(&vault, &request("stretch", Value::Check, "2026-12-03")).expect("timedot check");
    assert_eq!(stretch.target.format, Format::Timedot);
    let timedot = read(&vault, "time.timedot");
    // Core's timedot writer: a new day after a blank line, the amount's
    // right edge at column 40.
    assert!(
        timedot.ends_with(&format!(
            "\n\n2026-12-03\n    habits:stretch{}1h\n",
            " ".repeat(20)
        )),
        "{timedot}"
    );

    let mut req = request(
        "code",
        Value::Span {
            start: 13 * 3600,
            end: 14 * 3600 + 15 * 60,
        },
        "2026-12-03",
    );
    req.note = "review".into();
    let session = log_it(&vault, &req).expect("timeclock");
    assert_eq!(session.target.format, Format::Timeclock);
    assert_eq!(
        session.text,
        "i 2026-12-03 13:00:00 projects:code  review\no 2026-12-03 14:15:00 projects:code\n"
    );

    // A plain duration can't be a session: the timeclock file is skipped,
    // and with no declaration the main journal takes it.
    let plain = log_it(
        &vault,
        &request("code", Value::Number(dec("1.5")), "2026-12-04"),
    )
    .expect("journal");
    assert_eq!(plain.target.why, entry::Why::Main);
    assert_eq!(plain.text, "2026-12-04\n    (projects:code)  1.5 h\n");
}

/// Books of one main file and the files it includes, and what a quick-log
/// line writes in them.
fn quick_in(vault: &Arc<MemVault>, line: &str) -> Result<Logged, TrackError> {
    let log = quick::parse(line, &trackers(vault), "2026-12-07")?;
    log_it(vault, &log.request())
}

#[test]
fn minutes_that_are_not_a_round_part_of_an_hour_go_to_timedot_as_typed() {
    for (typed, written) in [
        ("10m", "10m"),
        ("20m", "20m"),
        ("50m", "50m"),
        ("1h20m", "80m"),
        ("45m", "45m"),
        ("0.01h", "0.6m"),
    ] {
        let vault = vault();
        let logged = quick_in(&vault, &format!("{typed} writing")).expect(typed);
        assert!(
            logged.text.ends_with(&format!(" {written}\n")),
            "{typed}: {}",
            logged.text
        );
    }
}

#[test]
fn a_duration_is_written_in_the_unit_its_tracker_counts() {
    let vault = Arc::new(MemVault::with_root("/books").with_file(
        "main.journal",
        "account focus  ; track: duration, unit: min\n\
         account yoga  ; track: duration, unit: hours\n\
         account chores  ; track: duration, unit: rounds\n",
    ));
    for (line, amount) in [
        ("1h focus", "60 min"),
        ("30m focus", "30 min"),
        ("1h20m focus", "80 min"),
        ("30 focus", "30 min"),
        ("30 min focus", "30 min"),
        ("9:00-10:30 focus", "90 min"),
        ("90m yoga", "1.5 hours"),
        ("9:00-10:30 yoga", "1.5 hours"),
        ("3 rounds chores", "3 rounds"),
    ] {
        let logged = quick_in(&vault, line).expect(line);
        assert!(
            logged.text.ends_with(&format!(")  {amount}\n")),
            "{line}: {}",
            logged.text
        );
    }
    let before = read(&vault, "main.journal");
    for line in ["1h chores", "9:00-10:30 chores"] {
        let error = quick_in(&vault, line).expect_err(line).to_string();
        assert!(error.contains("counted in rounds"), "{line}: {error}");
    }
    assert_eq!(read(&vault, "main.journal"), before);
}

#[test]
fn minutes_go_to_a_timedot_file_as_minutes() {
    let vault = Arc::new(
        MemVault::with_root("/books")
            .with_file(
                "main.journal",
                "account focus  ; track: duration, unit: min, file: time.timedot\n\
                 include time.timedot\n",
            )
            .with_file("time.timedot", "2026-12-01\n    focus  15m\n"),
    );
    let logged = quick_in(&vault, "30 focus").expect("minutes");
    assert!(logged.text.ends_with(" 30m\n"), "{}", logged.text);
}

/// Hours in a time file read as the minutes a tracker counts, everywhere the
/// card's reading is shown, and its journal entries stay as they are.
#[test]
fn a_tracker_in_minutes_reads_its_time_files_in_minutes() {
    let vault = Arc::new(
        MemVault::with_root("/books")
            .with_file(
                "main.journal",
                "account focus  ; track: duration, unit: min\n\
                 include time.timedot\ninclude clock.timeclock\n\n\
                 ~ daily\n    (focus)  30 min\n\n\
                 2026-12-04 journal\n    (focus)  40 min\n",
            )
            .with_file(
                "time.timedot",
                "2026-12-05\n    focus  10m\n    focus  20m\n\n2026-12-06\n    focus  20m\n",
            )
            .with_file(
                "clock.timeclock",
                "i 2026-12-06 09:00:00 focus\no 2026-12-06 09:15:00 focus\n",
            ),
    );
    let journal = parse_journal_in(&*vault, &path("main.journal"), &Default::default())
        .expect("parses")
        .journal;
    let trackers = Trackers::read(&journal);
    assert_eq!(trackers.warnings, []);
    let tracker = trackers.get("focus").expect("a tracker");
    let goals = goals::goals(&journal, tracker);
    let card = summary::card(&journal, tracker, &goals, "2026-12-07").expect("a card");
    let days: Vec<_> = card.days[3..].iter().map(|d| (d.value, d.done)).collect();
    assert_eq!(
        days,
        [
            (Some(dec("40")), true),
            (Some(dec("30")), true),
            (Some(dec("35")), true),
            (None, false)
        ]
    );
    assert_eq!(card.streak.map(|s| s.current), Some(3));

    let entries: Vec<_> = summary::recent(&journal, tracker, 9)
        .into_iter()
        .map(|e| (e.date, e.value.map(entry::plain), e.unit))
        .collect();
    let min = |date: &str, value: &str| (date.to_string(), Some(value.to_string()), "min".into());
    assert_eq!(
        entries,
        [
            min("2026-12-06", "15"),
            min("2026-12-06", "20"),
            min("2026-12-05", "20"),
            min("2026-12-05", "10"),
            min("2026-12-04", "40"),
        ]
    );

    let card = summary::card(&journal, tracker, &goals, "2026-12-06").expect("a card");
    let glance = glance::glance("main.journal", &journal, tracker, &card);
    assert_eq!(glance.value.as_deref(), Some("35 min"));
    assert_eq!(glance.goal.map(|g| g.words).as_deref(), Some("goal met"));
}

#[test]
fn a_tracker_in_hours_counts_a_timeclocks_hours_by_any_name() {
    let vault = MemVault::with_root("/books")
        .with_file(
            "main.journal",
            "account code  ; track: duration, unit: hours\ninclude clock.timeclock\n",
        )
        .with_file(
            "clock.timeclock",
            "i 2026-12-07 09:00:00 code\no 2026-12-07 10:30:00 code\n",
        );
    let journal = parsed(&vault);
    let trackers = Trackers::read(&journal);
    assert_eq!(trackers.warnings, []);
    let tracker = trackers.get("code").expect("a tracker");
    let card = summary::card(&journal, tracker, &Goals::default(), "2026-12-07");
    assert_eq!(card.and_then(|c| c.value), Some(dec("1.5")));
}

/// Books that write decimals with a comma: euros by their directive, km and
/// kg by what the other amounts do.
const COMMA_BOOKS: &str = "\
commodity 1.000,00 €
account bike       ; track: sum, unit: km
account weight     ; track: level, unit: kg
account writing    ; track: duration
account expenses:kaffee  ; type: X
account assets:bar       ; type: C
account budget:fun       ; track: money, from: assets:bar, unit: €

2026-12-01 Bäckerei
    expenses:kaffee   3,20 €
    assets:bar
";

fn logged_in(books: &str, line: &str) -> Result<String, String> {
    let vault = Arc::new(MemVault::with_root("/books").with_file("main.journal", books));
    match quick_in(&vault, line) {
        Ok(logged) => Ok(logged.text),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_comma_is_a_decimal_mark_in_books_that_write_one() {
    for (line, text) in [
        ("bike 3,1", "2026-12-07\n    (bike)  3,1 km\n"),
        ("bike 3,1km", "2026-12-07\n    (bike)  3,1 km\n"),
        ("bike 0,75 km", "2026-12-07\n    (bike)  0,75 km\n"),
        ("bike -2,5", "2026-12-07\n    (bike)  -2,5 km\n"),
        ("weight 81,250", "2026-12-07\n    (weight)  = 81,250 kg\n"),
        // An iPhone sends `.` whatever its region.
        ("bike 3.1", "2026-12-07\n    (bike)  3,1 km\n"),
        ("weight 81.250", "2026-12-07\n    (weight)  = 81,250 kg\n"),
        ("bike 1.234,5", "2026-12-07\n    (bike)  1234,5 km\n"),
        ("bike 1,234.5", "2026-12-07\n    (bike)  1234,5 km\n"),
        ("bike 1.234.567", "2026-12-07\n    (bike)  1234567 km\n"),
        ("writing 1,5h", "2026-12-07\n    (writing)  1,5\n"),
        ("writing 1h7,5m", "2026-12-07\n    (writing)  1,125\n"),
        (
            "fun 4,50",
            "2026-12-07\n    budget:fun  4,50 €\n    assets:bar\n",
        ),
    ] {
        assert_eq!(logged_in(COMMA_BOOKS, line).as_deref(), Ok(text), "{line}");
    }
    for (line, says) in [
        ("bike 1,2,3", "write it like 1234,50"),
        ("bike 12.34,5", "write it like 1234,50"),
        ("bike 3,1 mi", "counted in km"),
    ] {
        let error = logged_in(COMMA_BOOKS, line).expect_err(line);
        assert!(error.contains(says), "{line}: {error}");
    }
}

#[test]
fn the_mark_is_the_units_own_before_the_books() {
    let bike = |books: &str, line: &str| {
        logged_in(
            &format!("account bike  ; track: sum, unit: km\n{books}"),
            line,
        )
    };
    let entry = |amount: &str| Ok(format!("2026-12-07\n    (bike)  {amount}\n"));
    let refused = |result: Result<String, String>| {
        let error = result.expect_err("refused");
        assert!(error.contains("write 3.1"), "{error}");
    };
    let euros = "commodity 1.000,00 €\n";
    // The unit's own directive, either way.
    assert_eq!(bike("commodity 1,0 km\n", "bike 3,1"), entry("3,1 km"));
    refused(bike(&format!("{euros}commodity 1.0 km\n"), "bike 3,1"));
    // A `decimal-mark` directive, whatever the unit's amounts look like.
    let directive = "decimal-mark ,\n2026-12-01\n    (bike)  2 km\n2026-12-02\n    (bike)  4 km\n";
    assert_eq!(bike(directive, "bike 3,1"), entry("3,1 km"));
    assert_eq!(bike(directive, "bike 3.1"), entry("3,1 km"));
    // Else how its amounts are written; whole numbers say nothing.
    let seen = |amount: &str| {
        format!("{euros}2026-12-01\n    (bike)  {amount}\n2026-12-02\n    (bike)  4 km\n")
    };
    assert_eq!(bike(&seen("2,5 km"), "bike 3,1"), entry("3,1 km"));
    assert_eq!(bike(&seen("2 km"), "bike 3,1"), entry("3,1 km"));
    refused(bike(&seen("2.5 km"), "bike 3,1"));
    // Books that write both say nothing about a unit of their own.
    refused(bike(&format!("{euros}commodity $1,000.00\n"), "bike 3,1"));
    refused(bike("", "bike 3,1"));
    // A comma between thousands is clear in books that write a point.
    assert_eq!(bike("", "bike 1,234.5"), entry("1234.5 km"));
}

/// Included files with a `decimal-mark` each can't both be read as the
/// journal's last one says: better no entry than `31 km`.
#[test]
fn an_entry_that_would_read_as_another_number_is_not_written() {
    let vault = Arc::new(
        MemVault::with_root("/books")
            .with_file(
                "main.journal",
                "account bike  ; track: sum, unit: km\n\
                 include log.journal\ninclude euro.journal\n",
            )
            .with_file(
                "log.journal",
                "decimal-mark .\n\n2026-12-01\n    (bike)  2.5 km\n",
            )
            .with_file("euro.journal", "decimal-mark ,\n"),
    );
    let before = read(&vault, "log.journal");
    let error = quick_in(&vault, "bike 3.1").expect_err("refused");
    assert!(error.to_string().contains("reads back as 31 km"), "{error}");
    assert_eq!(read(&vault, "log.journal"), before);
}

#[test]
fn a_unit_is_declared_and_a_goal_written_with_the_books_comma() {
    let vault = Arc::new(MemVault::with_root("/books").with_file("main.journal", COMMA_BOOKS));
    let shared = || -> Arc<dyn Vault> { vault.clone() };
    let declared = declare_commodity(
        shared(),
        &main_path(),
        "km",
        Some("bike"),
        Outside::WriteThrough,
    )
    .expect("declared");
    assert_eq!(declared.line, "commodity 1,0 km");
    let weekly = GoalPeriod::Every(PeriodExpr::Weekly);
    for quantity in ["12.5", "13.5"] {
        set_goal(
            shared(),
            &main_path(),
            "bike",
            weekly,
            Some(dec(quantity)),
            Outside::WriteThrough,
        )
        .expect("a goal");
    }
    assert!(
        read(&vault, "main.journal").contains("~ weekly\n    (bike)  13,5 km\n"),
        "{}",
        read(&vault, "main.journal")
    );
}

#[test]
fn a_timeclock_session_may_run_past_midnight() {
    for (range, ends) in [
        ("23:30-00:30", "o 2026-12-04 00:30:00 projects:code\n"),
        ("22:00-00:00", "o 2026-12-04 00:00:00 projects:code\n"),
    ] {
        let vault = vault();
        let logged = quick_in(&vault, &format!("{range} code 2026-12-03")).expect(range);
        assert_eq!(logged.target.format, Format::Timeclock);
        assert!(logged.text.ends_with(ends), "{range}: {}", logged.text);
    }
}

#[test]
fn a_goal_in_another_commodity_is_left_alone() {
    let vault = Arc::new(MemVault::with_root("/books").with_file(
        "main.journal",
        "account bike  ; track: sum, unit: km\n\n~ weekly\n    (bike)  10 mi\n",
    ));
    let before = read(&vault, "main.journal");
    let set = |quantity| {
        let shared: Arc<dyn Vault> = vault.clone();
        goals::set_goal(
            shared,
            &main_path(),
            "bike",
            GoalPeriod::Every(PeriodExpr::Weekly),
            quantity,
            Outside::WriteThrough,
        )
    };
    let error = set(Some(dec("20")))
        .expect_err("20 mi isn't 20 km")
        .to_string();
    assert!(error.contains("10 mi") && error.contains("km"), "{error}");
    assert_eq!(read(&vault, "main.journal"), before);
    assert!(set(None).expect("it can be removed").changed);
}

#[test]
fn bad_requests_write_nothing() {
    let vault = vault();
    let before = |name: &str| read(&vault, name);
    let (main, log) = (before("main.journal"), before("log.journal"));
    let cases = [
        request("run", Value::Number(dec("1")), "2026-13-01"),
        request("run", Value::Check, "2026-12-01"),
        request("weight", Value::Span { start: 0, end: 60 }, "2026-12-01"),
        request("run", Value::Number(dec("0")), "2026-12-01"),
        LogRequest {
            tags: vec![("type".into(), "a, b".into())],
            ..request("run", Value::Number(dec("1")), "2026-12-01")
        },
        LogRequest {
            note: "a ; b".into(),
            ..request("run", Value::Number(dec("1")), "2026-12-01")
        },
        request("nothing", Value::Number(dec("1")), "2026-12-01"),
    ];
    for case in &cases {
        assert!(log_it(&vault, case).is_err(), "{case:?}");
    }
    assert_eq!(read(&vault, "main.journal"), main);
    assert_eq!(read(&vault, "log.journal"), log);
}

#[test]
fn a_note_that_reads_as_a_status_or_code_is_refused() {
    let vault = vault();
    let (main, log) = (read(&vault, "main.journal"), read(&vault, "log.journal"));
    for note in ["! call mum", "* done", "(5k) race"] {
        let case = LogRequest {
            note: note.into(),
            ..request("run", Value::Number(dec("1")), "2026-12-01")
        };
        let error = log_it(&vault, &case).expect_err(note);
        assert!(error.to_string().contains("read back"), "{error}");
        let money = entry::MoneyRequest {
            to: "expenses:coffee".into(),
            from: "assets:cash".into(),
            amount: dec("5"),
            commodity: "$".into(),
            date: "2026-12-01".into(),
            tags: Vec::new(),
            note: note.into(),
        };
        assert!(
            entry::money_transaction(&parsed(&vault), &money).is_err(),
            "{note}"
        );
    }
    assert_eq!(read(&vault, "main.journal"), main);
    assert_eq!(read(&vault, "log.journal"), log);
    let fine = LogRequest {
        note: " call mum (later) ".into(),
        ..request("run", Value::Number(dec("1")), "2026-12-01")
    };
    let logged = log_it(&vault, &fine).expect("logged");
    assert!(
        logged.text.starts_with("2026-12-01 call mum (later)\n"),
        "{}",
        logged.text
    );
}

#[test]
fn a_file_tag_that_cannot_hold_the_entry_is_an_error() {
    let vault = Arc::new(MemVault::with_root("/b").with_file(
        "main.journal",
        "account w  ; track: level, file: other.journal\n",
    ));
    let shared: Arc<dyn Vault> = vault.clone();
    let error = log(
        shared,
        &main_path(),
        &request("w", Value::Number(dec("1")), "2026-01-01"),
        &LogOptions::default(),
    )
    .expect_err("not included");
    assert!(error.to_string().contains("include it first"), "{error}");
}

#[test]
fn auto_sort_puts_the_file_back_in_date_order() {
    let vault = Arc::new(MemVault::with_root("/b").with_file(
        "main.journal",
        "2026-01-05\n    (x)  1\n\n2026-01-01\n    (x)  1\n",
    ));
    let shared: Arc<dyn Vault> = vault.clone();
    let logged = log(
        shared,
        &main_path(),
        &request("x", Value::Check, "2026-01-03"),
        &LogOptions {
            auto_sort: true,
            ..LogOptions::default()
        },
    )
    .expect("logged");
    assert!(logged.moved > 0);
    assert_eq!(
        read(&vault, "main.journal"),
        "2026-01-01\n    (x)  1\n\n2026-01-03\n    (x)  1\n\n2026-01-05\n    (x)  1\n"
    );
}

// ---------------------------------------------------------------------------
// Money lines
// ---------------------------------------------------------------------------

fn money(line: &str, today: &str) -> money::MoneyLog {
    let vault = vault();
    let journal = parsed(&vault);
    money::parse(
        line,
        &journal,
        &Trackers::read(&journal),
        today,
        money::Fixed::default(),
    )
    .expect("reads")
}

#[test]
fn a_money_line_writes_a_balanced_entry_in_the_to_accounts_file() {
    let vault = vault();
    let request = money("cash $5 coffee ; latte", "2026-12-07");
    let shared: Arc<dyn Vault> = vault.clone();
    let logged = log_money(shared, &main_path(), &request, &LogOptions::default()).expect("logged");
    assert_eq!(logged.account, "expenses:coffee");
    assert_eq!(logged.target.format, Format::Journal);
    assert_eq!(logged.undeclared_commodity, None);
    assert!(
        logged
            .text
            .contains("2026-12-07 latte\n    expenses:coffee  $5\n    assets:cash"),
        "{}",
        logged.text
    );
    let file = read(&vault, logged.target.file.as_str());
    assert!(
        file.contains("    expenses:coffee  $5\n    assets:cash\n"),
        "{file}"
    );
    // It balances: the journal still parses, with the entry in it.
    let journal = parsed(&vault);
    assert!(
        journal
            .transactions
            .iter()
            .any(|t| t.description == "latte")
    );
}

#[test]
fn money_goes_to_accounts_with_brackets_inside_their_names() {
    let vault = Arc::new(MemVault::with_root("/b").with_file(
        "main.journal",
        "account expenses:coffee [office]\naccount assets:cash (joint)\n\n2026-01-05\n    expenses:coffee [office]  $1\n    assets:cash (joint)\n",
    ));
    let entry = |to: &str| money::MoneyLog {
        to: to.to_string(),
        from: "assets:cash (joint)".to_string(),
        ..money("cash $5 coffee", "2026-01-06")
    };
    let log = |to: &str| {
        let shared: Arc<dyn Vault> = vault.clone();
        log_money(shared, &main_path(), &entry(to), &LogOptions::default())
    };
    let logged = log("expenses:coffee [office]").expect("logged");
    assert!(
        logged
            .text
            .contains("    expenses:coffee [office]  $5\n    assets:cash (joint)\n"),
        "{}",
        logged.text
    );
    // A leading bracket would make the posting virtual.
    let before = read(&vault, "main.journal");
    for account in [
        "(expenses:coffee)",
        "[expenses:coffee]",
        "(x) coffee",
        "* x",
    ] {
        assert!(log(account).is_err(), "{account}");
    }
    assert_eq!(read(&vault, "main.journal"), before);
}

#[test]
fn a_money_entry_is_date_ordered_and_auto_sorted() {
    let vault = Arc::new(MemVault::with_root("/b").with_file(
        "main.journal",
        "account expenses:coffee  ; type: X\naccount assets:cash  ; type: C\n\n2026-01-05\n    expenses:coffee  $1\n    assets:cash\n\n2026-01-01\n    expenses:coffee  $1\n    assets:cash\n",
    ));
    let journal = parsed(&vault);
    let request = money::parse(
        "cash 2 coffee 2026-01-03",
        &journal,
        &Trackers::read(&journal),
        "2026-01-10",
        money::Fixed::default(),
    )
    .expect("reads");
    let shared: Arc<dyn Vault> = vault.clone();
    let logged = log_money(
        shared,
        &main_path(),
        &request,
        &LogOptions {
            auto_sort: true,
            ..LogOptions::default()
        },
    )
    .expect("logged");
    assert!(logged.moved > 0);
    let text = read(&vault, "main.journal");
    let at = |date: &str| text.find(date).expect(date);
    assert!(
        at("2026-01-01") < at("2026-01-03") && at("2026-01-03") < at("2026-01-05"),
        "{text}"
    );
}

#[test]
fn a_money_entry_with_a_bad_note_writes_nothing() {
    let vault = vault();
    let before = read(&vault, "log.journal");
    let mut request = money("cash $5 coffee", "2026-12-07");
    request.note = "two\nlines".to_string();
    let shared: Arc<dyn Vault> = vault.clone();
    assert!(log_money(shared, &main_path(), &request, &LogOptions::default()).is_err());
    assert_eq!(read(&vault, "log.journal"), before);
}

// ---------------------------------------------------------------------------
// Tag index
// ---------------------------------------------------------------------------

#[test]
fn tags_rank_by_recency_then_frequency() {
    let journal = ledgeline_core::parse_journal(
        "2026-01-01 ; mood:ok\n    (run)  1  ; type:road\n\n\
         2026-01-02\n    (run)  1  ; type:road, route:park\n\n\
         2026-01-03\n    (run)  1  ; type:trail\n\n\
         2026-01-03\n    (run)  1  ; type:road, date:2025-12-31\n",
        "x.journal",
    )
    .expect("parses");
    let index = TagIndex::build(&journal);
    let run = index.account("run").expect("run");
    let names: Vec<(&str, &str, usize)> = run
        .names
        .iter()
        .map(|t| (t.name.as_str(), t.last_used.as_str(), t.count))
        .collect();
    // `type` last used on 2026-01-03 (the posting dated 2025-12-31 by its
    // own `date:` doesn't count as the 3rd); `date` itself is hidden.
    assert_eq!(
        names,
        [
            ("type", "2026-01-03", 4),
            ("route", "2026-01-02", 1),
            ("mood", "2026-01-01", 1),
        ]
    );
    let values: Vec<(&str, usize)> = run
        .get("type")
        .expect("type")
        .values
        .iter()
        .map(|v| (v.value.as_str(), v.count))
        .collect();
    assert_eq!(values, [("trail", 1), ("road", 3)], "recency first");

    let vault = vault();
    let trackers = trackers(&vault);
    let index = TagIndex::build(&parsed(&vault));
    let chips: Vec<String> = index
        .chips(trackers.get("fitness:run").expect("run"))
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(chips, ["type", "route"], "the `tags:` order");
}

// ---------------------------------------------------------------------------
// Goals
// ---------------------------------------------------------------------------

fn goal(
    vault: &Arc<MemVault>,
    tracker: &str,
    period: GoalPeriod,
    quantity: Option<&str>,
) -> Result<GoalWritten, TrackError> {
    let shared: Arc<dyn Vault> = vault.clone();
    set_goal(
        shared,
        &main_path(),
        tracker,
        period,
        quantity.map(dec),
        Outside::WriteThrough,
    )
}

#[test]
fn goals_read_and_a_level_target_is_noted() {
    let vault = vault();
    let journal = parsed(&vault);
    let trackers = Trackers::read(&journal);
    let run = goals(&journal, trackers.get("fitness:run").expect("run"));
    assert_eq!(run.budgets.len(), 1);
    assert_eq!(
        run.budgets[0].period,
        Some(GoalPeriod::Every(PeriodExpr::Weekly))
    );
    assert_eq!(run.budgets[0].amount, dec("20"));
    assert_eq!(run.budgets[0].unit.as_deref(), Some("mi"));
    assert!(run.target.is_none());
    assert!(run.warning.is_none());
    let weight = goals(&journal, trackers.get("body:weight").expect("weight"));
    assert_eq!(weight.target.map(|t| t.value), Some(dec("175")));
}

#[test]
fn goals_are_set_added_and_removed_through_periodic() {
    let vault = vault();
    let weekly = GoalPeriod::Every(PeriodExpr::Weekly);
    let written = goal(&vault, "run", weekly, Some("25")).expect("set");
    assert_eq!(written.file, path("goals.journal"));
    assert_eq!(
        read(&vault, "goals.journal"),
        "~ weekly\n    (fitness:run)  25 mi\n"
    );

    goal(&vault, "pages", weekly, Some("50")).expect("joins the weekly rule");
    assert_eq!(
        read(&vault, "goals.journal"),
        "~ weekly\n    (fitness:run)  25 mi\n    (log:pages)       50\n"
    );
    let monthly = goal(
        &vault,
        "run",
        GoalPeriod::Every(PeriodExpr::Monthly),
        Some("90"),
    )
    .expect("a second period is allowed");
    assert_eq!(
        monthly.warning.as_deref(),
        Some(
            "fitness:run has goals weekly 25 mi + monthly 90 mi; hledger adds them, so a budget \
             report counts every goal that falls in its period (a month gets a monthly goal plus \
             each week starting in it)"
        )
    );
    assert!(
        goals(
            &parsed(&vault),
            trackers(&vault).get("fitness:run").expect("run")
        )
        .warning
        .is_some()
    );
    assert!(
        read(&vault, "goals.journal").ends_with("~ monthly\n    (fitness:run)  90 mi\n"),
        "{}",
        read(&vault, "goals.journal")
    );
    let removed = goal(&vault, "run", weekly, None).expect("removed");
    assert_eq!(removed.warning, None, "one goal left");
    assert_eq!(
        read(&vault, "goals.journal"),
        "~ weekly\n    (log:pages)       50\n\n~ monthly\n    (fitness:run)  90 mi\n"
    );
    let unchanged = goal(&vault, "mood", weekly, None).expect("nothing to remove");
    assert!(!unchanged.changed);
}

#[test]
fn weekday_goals_for_rest_days() {
    let vault = vault();
    goal(&vault, "floss", GoalPeriod::Weekdays, Some("1")).expect("added");
    assert!(
        read(&vault, "goals.journal").ends_with("\n~ every weekday\n    (habits:floss)  1\n"),
        "{}",
        read(&vault, "goals.journal")
    );
    goal(&vault, "floss", GoalPeriod::Weekdays, Some("2")).expect("set");
    assert!(read(&vault, "goals.journal").ends_with("(habits:floss)  2\n"));
    goal(&vault, "floss", GoalPeriod::Weekdays, None).expect("removed");
    assert_eq!(read(&vault, "goals.journal"), format!("{GOALS}\n"));
}

// ---------------------------------------------------------------------------
// Save as tracker
// ---------------------------------------------------------------------------

#[test]
fn save_as_tracker_edits_or_adds_the_directive() {
    let vault = vault();
    let shared: Arc<dyn Vault> = vault.clone();
    let saved = save_as_tracker(
        shared.clone(),
        &main_path(),
        "log:steps",
        Kind::Sum,
        Some("steps"),
        Outside::WriteThrough,
    )
    .expect("edited");
    assert!(!saved.added);
    assert_eq!(
        saved.line,
        "account log:steps          ; alias: steps, track:sum, unit:steps"
    );
    let added = save_as_tracker(
        shared.clone(),
        &main_path(),
        "habits:floss",
        Kind::Check,
        None,
        Outside::WriteThrough,
    )
    .expect("added");
    assert!(added.added);
    assert!(read(&vault, "main.journal").ends_with("account habits:floss  ; track:check\n"));
    let trackers = trackers(&vault);
    assert_eq!(
        trackers.get("habits:floss").map(|t| &t.source),
        Some(&Source::Declared)
    );
    let again = save_as_tracker(
        shared,
        &main_path(),
        "habits:floss",
        Kind::Check,
        None,
        Outside::WriteThrough,
    )
    .expect("no-op");
    assert!(!again.changed);
}

// ---------------------------------------------------------------------------
// Commodities
// ---------------------------------------------------------------------------

#[test]
fn log_and_save_report_an_undeclared_unit() {
    let vault = vault();
    let run = log_it(
        &vault,
        &request("run", Value::Number(dec("1")), "2026-12-06"),
    )
    .expect("run");
    assert_eq!(run.undeclared_commodity, None, "commodity 1.0 mi");
    let mood = log_it(
        &vault,
        &request("mood", Value::Number(dec("3")), "2026-12-06"),
    )
    .expect("written all the same");
    assert_eq!(mood.undeclared_commodity.as_deref(), Some("pts"));
    let writing = log_it(
        &vault,
        &request("writing", Value::Number(dec("1")), "2026-12-06"),
    )
    .expect("timedot");
    assert_eq!(writing.undeclared_commodity, None, "hours are bare numbers");

    let shared: Arc<dyn Vault> = vault.clone();
    let saved = save_as_tracker(
        shared,
        &main_path(),
        "log:steps",
        Kind::Sum,
        Some("steps"),
        Outside::WriteThrough,
    )
    .expect("saved");
    assert_eq!(saved.missing_commodity.as_deref(), Some("steps"));
}

fn declare(vault: &Arc<MemVault>, unit: &str, near: Option<&str>) -> CommodityDeclared {
    let shared: Arc<dyn Vault> = vault.clone();
    declare_commodity(shared, &main_path(), unit, near, Outside::WriteThrough).expect("declared")
}

#[test]
fn declare_commodity_goes_with_the_other_directives() {
    let vault = vault();
    let pts = declare(&vault, "pts", Some("mood"));
    assert_eq!(
        (pts.line.as_str(), pts.changed),
        ("commodity 1.0 pts", true)
    );
    assert!(
        read(&vault, "main.journal").starts_with(
            "commodity 1.0 mi\ncommodity 1.0 lb\ncommodity 1.0 pts\n\naccount fitness"
        ),
        "{}",
        read(&vault, "main.journal")
    );
    // A currency: two places at least, in its seen style.
    assert_eq!(declare(&vault, "$", None).line, "commodity $1.00");
    // Declared already (styled or symbol-only): nothing written.
    let again = declare(&vault, "mi", None);
    assert!(!again.changed);
    let journal = parsed(&vault);
    let trackers = Trackers::read(&journal);
    let parsed_books =
        parse_journal_in(&*vault, &main_path(), &Default::default()).expect("parses");
    assert_eq!(
        missing_commodity(
            &parsed_books,
            trackers.get("mood").and_then(|t| t.unit.as_deref())
        ),
        None
    );
    assert!(
        declared_commodities(&parsed_books)
            .is_superset(&["$", "lb", "mi", "pts"].map(String::from).into())
    );
}

#[test]
fn declare_commodity_skips_comment_blocks() {
    let vault = Arc::new(MemVault::with_root("/b").with_file(
        "main.journal",
        "commodity 1.0 kg\n\ncomment\ncommodity 1.0 pts\nend comment\n\n\
         account mood  ; track: score\n\n2026-01-01\n    (mood)  3 pts\n",
    ));
    let pts = declare(&vault, "pts", Some("mood"));
    assert!(
        pts.changed,
        "a directive in a comment block declares nothing"
    );
    assert_eq!(
        read(&vault, "main.journal"),
        "commodity 1.0 kg\ncommodity 1.0 pts\n\ncomment\ncommodity 1.0 pts\nend comment\n\n\
         account mood  ; track: score\n\n2026-01-01\n    (mood)  3 pts\n",
        "after the last real directive, not inside the block"
    );
}

#[test]
fn declare_commodity_above_the_account_else_at_the_end() {
    let vault = Arc::new(
        MemVault::with_root("/b")
            .with_file(
                "main.journal",
                "include accounts.journal\n\n2026-01-01\n    (mood)  3.25 pts\n",
            )
            .with_file(
                "accounts.journal",
                "; trackers\naccount mood  ; track: score\n",
            ),
    );
    let pts = declare(&vault, "pts", Some("mood"));
    assert_eq!(pts.file, path("accounts.journal"));
    assert_eq!(pts.line, "commodity 1.00 pts", "the places already used");
    assert_eq!(
        read(&vault, "accounts.journal"),
        "; trackers\ncommodity 1.00 pts\naccount mood  ; track: score\n"
    );
    let symbol_only =
        Arc::new(MemVault::with_root("/b").with_file("main.journal", "commodity mi\n"));
    assert!(
        !declare(&symbol_only, "mi", None).changed,
        "symbol-only counts"
    );
    let bare = Arc::new(
        MemVault::with_root("/b").with_file("main.journal", "2026-01-01\n    (x)  1 km\n"),
    );
    declare(&bare, "km", None);
    assert_eq!(
        read(&bare, "main.journal"),
        "2026-01-01\n    (x)  1 km\n\ncommodity 1.0 km\n"
    );
}

#[test]
fn a_goal_that_takes_over_from_another_does_not_stack() {
    let warning = |first: &str| {
        let main = format!(
            "account fitness:run  ; track: sum\n\n~ weekly {first}\n    (fitness:run)  5\n\n\
             ~ weekly from 2026-11-30\n    (fitness:run)  10\n"
        );
        let journal = parsed(&MemVault::with_root("/books").with_file("main.journal", main));
        let trackers = Trackers::read(&journal);
        let tracker = trackers.get("fitness:run").expect("a tracker");
        goals(&journal, tracker).warning
    };
    assert_eq!(warning("from 2026-06-01 to 2026-11-30"), None);
    assert!(
        warning("from 2026-06-01").is_some(),
        "both apply from 30 Nov"
    );
}
