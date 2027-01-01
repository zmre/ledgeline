//! A suggested filter means the same to hledger, pasted into a terminal after
//! an hledger command, as it does here ([`ledgeline_core::suggest`]).
//!
//! Runs with `LEDGELINE_HLEDGER_SCOPE_CHECK=1` (set by `just hledger-checks`)
//! against the hledger binary (`LEDGELINE_HLEDGER`, else `hledger` on `PATH`).

#![cfg(unix)]

use std::process::Command;

use ledgeline_core::parse_journal;
use ledgeline_core::suggest::{Place, Suggestion, Vocabulary};

/// Names with something in them that a pattern, a quote or a shell reads.
const BOOKS: &str = "\
2026-01-01 Corner Market
    expenses:food               $10.00
    assets:bank

2026-01-02 CORNER MARKET #12
    expenses:food:eating out    $10.00
    assets:bank

2026-01-03 O'Brien (Boulder) Garage | tyres
    expenses:car                $10.00  ; project: corner lot
    assets:bank

2026-01-04 O'Brien \"Boulder\" Garage
    expenses:car                10 EUR
    assets:bank

2026-01-05 A+B $5 store! `now` [new] {x} \\ ^ *
    expenses:car (2)            $10.00  ; project: a|b
    assets:bank

2026-01-06 'quoted'
    expenses:car                $10.00
    assets:bank

2026-01-07 quoted
    expenses:car                $10.00
    assets:bank

2026-01-08 Café Zürich
    expenses:café               $10.00
    assets:bank

2026-01-09 Buy some shares
    assets:broker               1 OAK @ $10.00
    assets:broker               1 OAKS @ $10.00
    assets:broker               1 \"FERN.B\" @ $10.00
    assets:broker               1 \"FERNXB\" @ $10.00
    assets:broker               1 \"HARBOR 4.5% '31\" @ $10.00
    assets:broker               1 \"^TIMBER\" @ $10.00
    assets:broker               1 \"XTIMBER\" @ $10.00
    assets:bank
";

/// Text typed, one piece of every name above and every kind of term.
const TYPED: [&str; 27] = [
    "corner",
    "o'brien",
    "boulder",
    "a+b",
    "quoted",
    "café",
    "food",
    "eating",
    "car",
    "project",
    "tag:project=a",
    "tag:project=c",
    "cur:$",
    "cur:e",
    "type:x",
    "status:",
    "payee:corner or quoted",
    "payee:café payee:corner",
    "not:payee:o'b",
    "car or café",
    "cur:$ cur:e",
    "find:x (2)",
    "oak",
    "fern",
    "harbor",
    "timber",
    "cur:OAK fern.b",
];

#[test]
fn a_suggestion_means_the_same_to_hledger_in_a_shell() {
    const CHECK: &str = "LEDGELINE_HLEDGER_SCOPE_CHECK";
    if std::env::var_os(CHECK).is_none() {
        eprintln!("skipping: set {CHECK}=1 (or run `just hledger-checks`)");
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let dir = tempfile::tempdir().expect("a scratch folder");
    let file = dir.path().join("books.journal");
    std::fs::write(&file, BOOKS).expect("written");
    let journal = parse_journal(BOOKS, "books.journal").expect("parses");
    let vocabulary = Vocabulary::of(&journal);

    let mut checked = 0;
    let suggestions = TYPED.iter().flat_map(|typed| {
        vocabulary
            .suggest(typed, "", Place::Reports)
            .into_iter()
            .flat_map(
                |Suggestion {
                     text, spellings, ..
                 }| {
                    std::iter::once(text).chain(spellings.into_iter().map(|one| one.text))
                },
            )
    });
    for text in suggestions.map(|text| text.before) {
        let ours = ledgeline_core::scope::Filter::parse(&text, "2026-02-01")
            .unwrap_or_else(|why| panic!("{text}: {why}"))
            .expect("a filter")
            .apply(&journal);
        let ours: Vec<String> = ours
            .entries(&journal)
            .into_iter()
            .flat_map(|entry| {
                entry
                    .postings()
                    .map(|posting| format!("{} {}", entry.txn.date, posting.account.0))
                    .collect::<Vec<_>>()
            })
            .collect();
        let output = Command::new("sh")
            .arg("-c")
            .arg(format!("\"$1\" -f \"$2\" reg -O csv {text}"))
            .arg("sh")
            .arg(&hledger)
            .arg(&file)
            .output()
            .expect("sh runs");
        assert!(
            output.status.success(),
            "{text}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let theirs: Vec<String> = csv::Reader::from_reader(output.stdout.as_slice())
            .records()
            .map(|record| {
                let record = record.expect("csv");
                format!("{} {}", &record[1], &record[4])
            })
            .collect();
        assert_eq!(ours, theirs, "{text}");
        checked += 1;
    }
    assert!(checked > 40, "only {checked} checked");
}
