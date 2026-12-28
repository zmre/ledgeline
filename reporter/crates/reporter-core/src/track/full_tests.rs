//! Full entries and templates over an in-memory vault: rows as
//! written, the real rows' balance in words, the target file, templates read
//! (ties, last use, what is left out), and "Use as template" as a one-line
//! edit. The same entries are read back by hledger 2.0 in
//! `tests/track_hledger.rs`.

use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::parse::parse_journal_in;
use ledgeline_core::vault::{MemVault, Vault, VaultPath};

use super::entry::Why;
use super::*;

/// Invented books: a reading tracker in its own file, a lift log with a
/// template, and a money pair.
const MAIN: &str = "\
commodity 1.0 lb

account reading            ; unit: min
account reading:books      ; track: sum, unit: book
account fitness:lift       ; file: lift.journal
account expenses:books
account assets:cash

include lift.journal
include time.timedot

2026-12-01 Dune  ; format:paper
    (reading:books)  1 book
    (reading:pages)  412 page
";

const LIFT: &str = "\
2026-12-02 Lift  ; session:A, template:Lift
    (fitness:lift:squat:reps)  15 rep
    (fitness:lift:squat:volume)  3375 lb  ; 3x5
    (fitness:lift:squat:weight)  = 225 lb

2026-12-04 Lift  ; session:B
    (fitness:lift:squat:reps)  15 rep
    (fitness:lift:squat:volume)  3450 lb
    (fitness:lift:squat:weight)  = 230 lb
";

const TIMEDOT: &str = "2026-12-03\nprojects:code  1h\n";

fn vault() -> Arc<MemVault> {
    Arc::new(
        MemVault::with_root("/books")
            .with_file("main.journal", MAIN)
            .with_file("lift.journal", LIFT)
            .with_file("time.timedot", TIMEDOT),
    )
}

fn path(name: &str) -> VaultPath {
    VaultPath::new(name).expect("path")
}

fn read(vault: &MemVault, name: &str) -> String {
    String::from_utf8(vault.read(&path(name)).expect("read")).expect("utf8")
}

fn parsed(vault: &MemVault) -> ledgeline_core::Journal {
    parse_journal_in(vault, &path("main.journal"), &Default::default())
        .expect("parses")
        .journal
}

/// A template row as a tuple: account, amount, commodity, level, real.
type Shape<'a> = (&'a str, Option<Dec>, Option<&'a str>, bool, bool);

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("number")
}

fn row(account: &str, amount: Option<&str>, commodity: Option<&str>) -> Row {
    Row {
        account: account.to_string(),
        amount: amount.map(dec),
        commodity: commodity.map(str::to_string),
        ..Row::default()
    }
}

fn book() -> FullEntry {
    FullEntry {
        date: "2026-12-08".into(),
        description: "The Left Hand of Darkness".into(),
        tags: vec![
            ("author".into(), "Le Guin".into()),
            ("format".into(), "audio".into()),
        ],
        rows: vec![
            row("reading:books", Some("1"), Some("book")),
            row("reading:minutes", Some("540"), Some("min")),
        ],
        ..FullEntry::default()
    }
}

fn log_it(
    vault: &Arc<MemVault>,
    entry: &FullEntry,
    template: Option<&str>,
) -> Result<Logged, TrackError> {
    let shared: Arc<dyn Vault> = vault.clone();
    log_full(
        shared,
        &path("main.journal"),
        entry,
        template,
        &LogOptions::default(),
    )
}

fn invalid(result: Result<Logged, TrackError>) -> String {
    match result {
        Err(TrackError::Invalid(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Full entries
// ---------------------------------------------------------------------------

#[test]
fn a_book_is_one_transaction_of_two_rows_after_the_trackers_latest_posting() {
    let vault = vault();
    let logged = log_it(&vault, &book(), None).expect("logged");
    assert_eq!(logged.target.file, path("main.journal"));
    assert_eq!(logged.target.why, Why::LatestPosting);
    assert_eq!(
        logged.text,
        "2026-12-08 The Left Hand of Darkness  ; author:Le Guin, format:audio\n    \
         (reading:books)    1 book\n    (reading:minutes)  540 min\n"
    );
    let journal = parsed(&vault);
    let txn = journal.transactions.last().expect("written");
    assert_eq!(txn.tags.len(), 2);
    assert_eq!(read(&vault, "lift.journal"), LIFT, "nothing else written");
}

#[test]
fn a_lift_has_a_level_row_and_a_row_comment_and_goes_to_the_file_tag() {
    let vault = vault();
    let mut weight = row("fitness:lift:bench:weight", Some("155"), Some("lb"));
    weight.level = true;
    let mut volume = row("fitness:lift:bench:volume", Some("2325"), Some("lb"));
    volume.comment = "3x5".into();
    let entry = FullEntry {
        date: "2026-12-03".into(),
        description: "Lift".into(),
        tags: vec![("session".into(), "A".into())],
        note: "felt strong".into(),
        rows: vec![
            row("fitness:lift:bench:reps", Some("15"), Some("rep")),
            volume,
            weight,
        ],
        save_as: None,
    };
    // The first row's account inherits `file: lift.journal` but isn't a
    // tracker yet: it goes by its own postings (none), its declaration
    // (none), then the main journal. A tracker's `file:` is honoured.
    let logged = log_it(&vault, &entry, None).expect("logged");
    assert_eq!(logged.target.file, path("main.journal"));
    assert_eq!(
        logged.text,
        "2026-12-03 Lift  ; felt strong, session:A\n    (fitness:lift:bench:reps)    15 rep\n    \
         (fitness:lift:bench:volume)  2325 lb  ; 3x5\n    (fitness:lift:bench:weight)  = 155 lb\n"
    );

    // Squat is a tracker (inferred from its postings) under `file:`.
    let mut squat = entry.clone();
    for r in &mut squat.rows {
        r.account = r.account.replace("bench", "squat");
    }
    let logged = log_it(&vault, &squat, None).expect("logged");
    assert_eq!(logged.target.file, path("lift.journal"));
    assert_eq!(logged.target.why, Why::FileTag);
    let lift = read(&vault, "lift.journal");
    assert!(
        lift.contains("= 225 lb\n\n2026-12-03 Lift  ; felt strong, session:A\n"),
        "date-ordered between the two sessions:\n{lift}"
    );
    let journal = parsed(&vault);
    let assigned = journal
        .transactions
        .iter()
        .find(|t| t.date == "2026-12-03" && t.source_file.ends_with("lift.journal"))
        .and_then(|t| t.postings.last())
        .and_then(|p| p.balance_assertion.as_ref())
        .map(|b| b.amount.quantity);
    assert_eq!(assigned, Some(dec("155")));
}

#[test]
fn an_accounts_name_may_have_brackets_inside() {
    let vault = vault();
    let real = |account: &str, amount: Option<&str>| Row {
        real: true,
        ..row(account, amount, Some("$"))
    };
    let entry = FullEntry {
        rows: vec![
            real("expenses:books (used)", Some("5")),
            Row {
                commodity: None,
                ..real("assets:cash [joint]", None)
            },
            row("reading:list (2026)", Some("1"), None),
        ],
        ..book()
    };
    let logged = log_it(&vault, &entry, None).expect("logged");
    assert!(
        logged.text.contains("(reading:list (2026))"),
        "{}",
        logged.text
    );
    let entry = FullEntry {
        rows: vec![row("(reading:list)", Some("1"), None)],
        ..book()
    };
    assert!(invalid(log_it(&vault, &entry, None)).contains("(reading:list)"));
}

#[test]
fn real_rows_must_balance_and_the_logger_says_why() {
    let vault = vault();
    let real = |account: &str, amount: Option<&str>| Row {
        real: true,
        ..row(account, amount, Some("$"))
    };
    let mut entry = FullEntry {
        date: "2026-12-08".into(),
        description: "Bookshop".into(),
        rows: vec![
            real("expenses:books", Some("18")),
            real("assets:cash", Some("-15")),
            row("reading:books", Some("1"), Some("book")),
        ],
        ..FullEntry::default()
    };
    let why = invalid(log_it(&vault, &entry, None));
    assert!(why.contains("don't balance: they add up to 3 $"), "{why}");

    entry.rows[1].amount = None;
    let logged = log_it(&vault, &entry, None).expect("one empty real row balances");
    assert_eq!(logged.target.why, Why::Declaration);
    assert!(
        logged
            .text
            .contains("    expenses:books   $18\n    assets:cash\n"),
        "{}",
        logged.text
    );

    entry.rows[0].amount = None;
    let why = invalid(log_it(&vault, &entry, None));
    assert!(why.contains("2 real rows have no amount"), "{why}");

    let lone = FullEntry {
        rows: vec![real("assets:cash", None)],
        ..entry.clone()
    };
    assert!(invalid(log_it(&vault, &lone, None)).contains("nothing to balance against"));

    let mut level = row("assets:cash", Some("100"), Some("$"));
    level.level = true;
    level.real = true;
    let levelled = FullEntry {
        rows: vec![level],
        ..entry.clone()
    };
    assert!(invalid(log_it(&vault, &levelled, None)).contains("a level row is virtual"));

    let empty = FullEntry {
        rows: vec![row("reading:books", None, None)],
        ..entry
    };
    assert!(invalid(log_it(&vault, &empty, None)).contains("a virtual row needs an amount"));
    assert_eq!(read(&vault, "lift.journal"), LIFT);
}

#[test]
fn what_would_read_back_otherwise_is_refused() {
    let vault = vault();
    let before = read(&vault, "main.journal");
    let cases: Vec<(FullEntry, &str)> = vec![
        (
            FullEntry {
                note: "at 6:30".into(),
                ..book()
            },
            "can't hold `:`",
        ),
        (
            FullEntry {
                description: "* done".into(),
                ..book()
            },
            "would not read back as typed",
        ),
        (
            FullEntry {
                description: "a; b".into(),
                ..book()
            },
            "can't hold `;`",
        ),
        (
            FullEntry {
                tags: vec![("author".into(), "Le Guin, Ursula".into())],
                ..book()
            },
            "can't be written",
        ),
        (
            FullEntry {
                date: "12-08".into(),
                ..book()
            },
            "is not a date",
        ),
        (
            FullEntry {
                rows: vec![row("(reading)", Some("1"), None)],
                ..book()
            },
            "can't be written as an account name",
        ),
        (
            FullEntry {
                rows: vec![row("reading:books", Some("1"), Some("bo\"ok"))],
                ..book()
            },
            "can't be written as a commodity",
        ),
        (
            FullEntry {
                rows: Vec::new(),
                ..book()
            },
            "at least one row",
        ),
        (
            FullEntry {
                rows: vec![row("reading:books", Some("1"), None); 41],
                ..book()
            },
            "at most 40 rows",
        ),
    ];
    for (entry, says) in cases {
        let why = invalid(log_it(&vault, &entry, None));
        assert!(why.contains(says), "{says:?} not in {why:?}");
    }
    assert_eq!(read(&vault, "main.journal"), before, "nothing written");
}

#[test]
fn an_entry_saved_as_a_template_carries_the_tag_and_a_taken_name_is_refused() {
    let vault = vault();
    let entry = FullEntry {
        save_as: Some(" Book ".into()),
        ..book()
    };
    let logged = log_it(&vault, &entry, None).expect("logged");
    assert!(
        logged.text.starts_with(
            "2026-12-08 The Left Hand of Darkness  ; author:Le Guin, format:audio, template:Book\n"
        ),
        "{}",
        logged.text
    );
    let templates = Templates::read(&parsed(&vault));
    assert!(templates.get("Book").is_some());

    let again = FullEntry {
        save_as: Some("Lift".into()),
        ..book()
    };
    let why = invalid(log_it(&vault, &again, None));
    assert!(
        why.contains("already called `Lift` (lift.journal:1)"),
        "{why}"
    );
    let bad = FullEntry {
        save_as: Some("a,b".into()),
        ..book()
    };
    assert!(invalid(log_it(&vault, &bad, None)).contains("can't hold `,`"));
}

#[test]
fn entry_accounts_start_with_the_unit_tag_else_the_latest_commodity() {
    let accounts = entry_accounts(&parsed(&vault()));
    let unit = |name: &str| {
        accounts
            .iter()
            .find(|a| a.account == name)
            .map(|a| a.unit.clone())
    };
    assert_eq!(unit("reading:books"), Some(Some("book".into())));
    assert_eq!(
        unit("reading:pages"),
        Some(Some("min".into())),
        "the unit tag is inherited"
    );
    assert_eq!(unit("fitness:lift:squat:weight"), Some(Some("lb".into())));
    assert_eq!(unit("expenses:books"), Some(None), "declared, never used");
    assert_eq!(unit("projects:code"), None, "time files aren't offered");
}

#[test]
fn entry_commodities_are_the_most_used_first_then_the_declared() {
    let vault = MemVault::with_root("/books").with_file(
        "a.journal",
        "commodity 1.0 km\n\n2026-12-01 a\n    (run)  3 mi\n\n2026-12-02 b\n    (run)  3 mi\n    (weight)  = 180 lb\n    (mood)  4\n",
    );
    let parsed = parse_journal_in(&vault, &path("a.journal"), &Default::default()).expect("parses");
    let declared = declared_commodities(&parsed);
    assert_eq!(
        entry_commodities(&parsed.journal, &declared),
        ["mi", "lb", "km"]
    );
}

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

#[test]
fn templates_are_tagged_transactions_with_their_shape_and_last_use() {
    let templates = Templates::read(&parsed(&vault()));
    assert!(templates.warnings.is_empty(), "{:?}", templates.warnings);
    let [lift] = templates.list.as_slice() else {
        panic!("{:?}", templates.list)
    };
    assert_eq!(lift.name, "Lift");
    assert_eq!(lift.description, "Lift");
    assert_eq!(lift.tags, [("session".to_string(), "A".to_string())]);
    assert_eq!(lift.line, 1);
    assert_eq!(
        lift.last_used.as_deref(),
        Some("2026-12-04"),
        "the B session has its description and accounts"
    );
    let shape: Vec<Shape<'_>> = lift
        .rows
        .iter()
        .map(|r| {
            (
                r.account.as_str(),
                r.amount,
                r.commodity.as_deref(),
                r.level,
                r.real,
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            (
                "fitness:lift:squat:reps",
                Some(dec("15")),
                Some("rep"),
                false,
                false
            ),
            (
                "fitness:lift:squat:volume",
                Some(dec("3375")),
                Some("lb"),
                false,
                false
            ),
            (
                "fitness:lift:squat:weight",
                Some(dec("225")),
                Some("lb"),
                true,
                false
            ),
        ]
    );
}

#[test]
fn a_tie_is_won_by_the_latest_and_bad_templates_are_left_out_with_a_warning() {
    let text = format!(
        "2026-12-05 Lift B  ; template:Lift\n    (x)  1\n\n\
         2026-12-01 Lift A  ; template:Lift\n    (x)  2\n\n\
         2026-12-01 Odd  ; template:Odd\n    [y]  1\n    [z]  -1\n\n\
         2026-12-01 Long  ; template:{}\n    (x)  1\n\n\
         2026-12-01 Cash  ; template:Cash\n    a  $1\n    b\n",
        "n".repeat(65)
    );
    let vault = MemVault::with_root("/b").with_file("main.journal", text);
    let templates = Templates::read(&parsed(&vault));
    let names: Vec<&str> = templates.list.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Cash", "Lift"]);
    assert_eq!(
        templates.get("Lift").map(|t| t.description.as_str()),
        Some("Lift B")
    );
    let cash = templates.get("Cash").expect("cash");
    assert_eq!(cash.rows[1].amount, None, "the elided real row stays empty");
    assert!(cash.rows.iter().all(|r| r.real));
    let warnings: Vec<&str> = templates
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings[0].contains("the latest, dated 2026-12-05, is used"));
    assert!(warnings[1].contains("[balanced virtual]"));
    assert!(warnings[2].contains("at most 64 characters"));
}

#[test]
fn an_entry_from_a_template_goes_to_the_templates_file_without_its_tag() {
    let vault = vault();
    let entry = FullEntry {
        date: "2026-12-08".into(),
        description: "Lift".into(),
        tags: vec![("session".into(), "A".into())],
        rows: vec![row("reading:minutes", Some("20"), Some("min"))],
        ..FullEntry::default()
    };
    let logged = log_it(&vault, &entry, Some("Lift")).expect("logged");
    assert_eq!(logged.target.file, path("lift.journal"));
    assert_eq!(logged.target.why, Why::Template);
    assert!(!logged.text.contains("template:"));
    // An unknown template name falls back to the first row's file.
    let logged = log_it(&self::vault(), &entry, Some("Nope")).expect("logged");
    assert_eq!(logged.target.file, path("main.journal"));
}

#[test]
fn use_as_template_adds_the_tag_to_the_header_and_nothing_else() {
    let vault = vault();
    let shared: Arc<dyn Vault> = vault.clone();
    let at = EntryAt {
        file: path("main.journal"),
        line: 12,
        date: "2026-12-01".into(),
        description: Some("Dune".into()),
    };
    let marked = mark_template(
        shared.clone(),
        &path("main.journal"),
        &at,
        "Book",
        Outside::Refuse,
    )
    .expect("marked");
    assert_eq!(marked.name, "Book");
    assert_eq!(
        read(&vault, "main.journal"),
        MAIN.replace(
            "2026-12-01 Dune  ; format:paper\n",
            "2026-12-01 Dune  ; format:paper, template:Book\n"
        )
    );
    // Again: already that template, nothing to do.
    mark_template(
        shared.clone(),
        &path("main.journal"),
        &at,
        "Book",
        Outside::Refuse,
    )
    .expect("a no-op");

    let moved = EntryAt {
        date: "2026-12-02".into(),
        ..at.clone()
    };
    assert!(matches!(
        mark_template(
            shared.clone(),
            &path("main.journal"),
            &moved,
            "X",
            Outside::Refuse
        ),
        Err(TrackError::Changed)
    ));
    // Another entry now at that line, same date: not the one listed.
    let other = EntryAt {
        description: Some("Not Dune".into()),
        ..at.clone()
    };
    assert!(matches!(
        mark_template(
            shared.clone(),
            &path("main.journal"),
            &other,
            "X",
            Outside::Refuse
        ),
        Err(TrackError::Changed)
    ));
    let lift = EntryAt {
        file: path("lift.journal"),
        line: 6,
        date: "2026-12-04".into(),
        description: None,
    };
    let taken = mark_template(
        shared.clone(),
        &path("main.journal"),
        &lift,
        "Book",
        Outside::Refuse,
    );
    assert!(matches!(taken, Err(TrackError::Invalid(why)) if why.contains("already called")));
    let time = EntryAt {
        file: path("time.timedot"),
        line: 2,
        date: "2026-12-03".into(),
        description: None,
    };
    let refused = mark_template(
        shared,
        &path("main.journal"),
        &time,
        "Code",
        Outside::Refuse,
    );
    assert!(matches!(refused, Err(TrackError::Invalid(why)) if why.contains("time file")));
    assert_eq!(read(&vault, "lift.journal"), LIFT);
}
