//! Whether a reconciled period still matches its statement, and what the
//! problem list says when it doesn't.
//!
//! With `LEDGELINE_HLEDGER_IMPORT_CHECK=1`, `hledger` and `hledger1` (when
//! there is one) are asked for the same statement figures.

use ledgeline_core::model::{AccountName, Commodity};
use ledgeline_core::reconcile::Checkpoints;
use ledgeline_core::reconcile::periods::{PeriodState, causes, check_periods};
use ledgeline_core::view::Classes;
use ledgeline_core::view::checks::{Severity, local_findings};
use ledgeline_core::{Dec, Journal, parse_journal};
use proptest::prelude::*;
use std::process::Command;

fn parse(text: &str) -> Journal {
    parse_journal(text, "test.journal").unwrap_or_else(|error| panic!("{error}\n{text}"))
}

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("a number")
}

fn states(text: &str) -> Vec<PeriodState> {
    let journal = parse(text);
    let checkpoints = Checkpoints::find(&journal);
    check_periods(&journal, &checkpoints)
        .iter()
        .map(|period| period.state)
        .collect()
}

/// What the problem list says: the entry it is on, and the message.
fn said(text: &str) -> Vec<(String, String)> {
    said_on("2026-12-31", text)
}

fn said_on(today: &str, text: &str) -> Vec<(String, String)> {
    let journal = parse(text);
    local_findings(&journal, &Classes::of(&journal), today)
        .into_iter()
        .filter(|finding| finding.rule == "reconciled-changed")
        .map(|finding| {
            assert_eq!(finding.severity, Severity::Warning);
            let txn = &journal.transactions[finding.position.expect("on an entry")];
            assert_eq!(txn.description, "Statement balance");
            (txn.date.clone(), finding.message)
        })
        .collect()
}

const MARCH: &str = "\
2026-03-01 * Opening balance
    assets:bank:checking    $1000.00
    equity:opening

2026-03-12 * Corner Shop
    expenses:food              $5.00
    assets:bank:checking

2026-03-28 * Landlord
    expenses:rent            $300.00
    assets:bank:checking    $-300.00  ; outstanding:2026-03-31

2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, statement:995.00
    assets:bank:checking       $0.00 = $695.00

";

const APRIL: &str = "\
2026-04-02 * Rail Pass
    expenses:travel           $20.00
    assets:bank:checking

2026-04-30 * Statement balance  ; assert:, reconciled:2026-04-30, statement:975.00
    assets:bank:checking       $0.00 = $675.00

";

fn entry(date: &str, name: &str, amount: &str) -> String {
    format!("{date} {name}\n    assets:bank:checking    ${amount}\n    expenses:misc\n\n")
}

#[test]
fn a_period_nobody_touched_matches() {
    assert_eq!(states(MARCH), [PeriodState::Matches]);
    assert!(said(MARCH).is_empty());
    let text = format!("{MARCH}{APRIL}");
    assert_eq!(states(&text), [PeriodState::Matches; 2]);
    assert!(said(&text).is_empty());
}

#[test]
fn an_entry_added_to_the_period_is_named_as_the_likely_cause() {
    let text = format!("{MARCH}{}", entry("2026-03-20", "Bookshop", "-7.50"));
    assert_eq!(states(&text), [PeriodState::Off(dec("-7.50"))]);
    assert_eq!(
        said(&text),
        [(
            "2026-03-31".into(),
            "March 31 no longer matches your checking statement. It's off by $7.50 since you \
             reconciled it. “Bookshop” on March 20 isn't cleared, so it may be new."
                .into()
        )]
    );
}

#[test]
fn days_of_another_year_are_said_with_it() {
    let text = format!("{MARCH}{}", entry("2026-03-20", "Bookshop", "-7.50"));
    let [(_, message)] = &said_on("2027-01-02", &text)[..] else {
        panic!("one problem")
    };
    assert_eq!(
        message,
        "March 31, 2026 no longer matches your checking statement. It's off by $7.50 since you \
         reconciled it. “Bookshop” on March 20, 2026 isn't cleared, so it may be new."
    );
}

/// hledger stops at the checkpoint's place in the file and passes this one.
#[test]
fn an_entry_of_the_same_day_further_down_is_noticed() {
    let text = format!("{MARCH}{}", entry("2026-03-31", "Late fee", "-9.00"));
    let journal = parse(&text);
    assert!(
        ledgeline_core::assertions::check_balance_assertions(&journal)
            .expect("adds up")
            .is_empty()
    );
    assert_eq!(states(&text), [PeriodState::Off(dec("-9.00"))]);
}

#[test]
fn a_copy_is_named_with_what_it_copies() {
    let text = format!(
        "{MARCH}{}",
        entry("2026-03-14", "* CORNER SHOP 0042", "-5.00")
    );
    let [(_, message)] = &said(&text)[..] else {
        panic!("one problem")
    };
    assert!(
        message.ends_with(
            "“CORNER SHOP 0042” on March 14 looks like a copy of “Corner Shop” on March 12."
        ),
        "{message}"
    );
}

#[test]
fn a_change_it_cannot_name_is_only_measured() {
    // The amount was edited, or an entry deleted: the books don't say.
    let text = MARCH.replace("$5.00", "$8.00");
    assert_eq!(
        said(&text),
        [(
            "2026-03-31".into(),
            "March 31 no longer matches your checking statement. It's off by $3.00 since you \
             reconciled it."
                .into()
        )]
    );
}

#[test]
fn a_change_is_reported_once_and_not_for_every_later_statement() {
    let text = format!("{MARCH}{APRIL}{}", entry("2026-03-20", "Bookshop", "-7.50"));
    assert_eq!(states(&text), [PeriodState::Off(dec("-7.50")); 2]);
    assert_eq!(said(&text).len(), 1);
    // April has a change of its own too.
    let text = format!("{text}{}", entry("2026-04-10", "Cinema", "-12.00"));
    let said = said(&text);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[1].1.contains("off by $19.50"), "{said:?}");
}

#[test]
fn changes_that_cannot_move_the_balance_are_not_changes() {
    let text = MARCH
        .replace("Corner Shop", "Corner Shop Ltd")
        .replace("expenses:food ", "expenses:groceries ")
        .replace("2026-03-12", "2026-03-15");
    assert!(said(&text).is_empty());
}

#[test]
fn a_statement_figure_that_is_not_a_number_is_never_called_a_match() {
    for figure in ["statement:about 995", "statement:", "statement:$995.00"] {
        let text = MARCH.replace("statement:995.00", figure);
        assert_eq!(states(&text), [PeriodState::Unknown], "{figure}");
        assert_eq!(said(&text).len(), 1, "{figure}");
    }
}

#[test]
fn a_check_that_cleared_later_leaves_march_as_it_was() {
    let text = format!("{MARCH}{APRIL}").replace("outstanding:2026-03-31", "reconciled:2026-04-30");
    assert_eq!(
        states(&text.replace("statement:975.00", "statement:675.00")),
        [PeriodState::Matches; 2]
    );
}

#[test]
fn each_currency_card_and_parent_account_is_checked_by_itself() {
    let text = "\
2026-03-01 * Opening
    assets:bank:multi       $100.00
    assets:bank:multi       50.00 EUR
    equity:opening

2026-03-10 * Bistro
    liabilities:visa        $-40.00
    expenses:food

2026-03-11 * Goal
    assets:save:holiday      $10.00
    assets:save              $-4.00
    income:misc

2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, statement:100.00
    assets:bank:multi         $0.00 = $100.00

2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, statement:50.00
    assets:bank:multi         0.00 EUR = 50.00 EUR

2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, statement:-40.00
    liabilities:visa          $0.00 = $-40.00

2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, statement:6.00
    assets:save               $0.00 =* $6.00

";
    assert_eq!(states(text), [PeriodState::Matches; 4]);
    let more = |lines: &str| states(&format!("{text}2026-03-20 New\n{lines}    equity:other\n"));
    let off = |at: usize, by: &str| {
        let mut all = [PeriodState::Matches; 4];
        all[at] = PeriodState::Off(dec(by));
        all
    };
    assert_eq!(more("    assets:bank:multi  1.00 EUR\n"), off(1, "1.00"));
    assert_eq!(more("    liabilities:visa  $-2.00\n"), off(2, "-2.00"));
    assert_eq!(more("    assets:save:car  $3.00\n"), off(3, "3.00"));
    assert_eq!(
        more("    assets:bank:multi:sub  $3.00\n"),
        [PeriodState::Matches; 4]
    );
}

/// The money beside the shares is what the statement is about.
#[test]
fn shares_in_the_account_do_not_count() {
    let text = "\
2026-03-01 * Opening
    assets:broker           $1000.00
    equity:opening

2026-03-10 * Buy
    assets:broker        10 AAPL {$50.00} @ $50.00
    assets:broker           $-500.00

2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, statement:500.00
    assets:broker             $0.00 = $500.00

2026-03-20 * Buy
    assets:broker         1 AAPL {$60.00} @ $60.00
    equity:gift
";
    assert_eq!(states(text), [PeriodState::Matches]);
    let lotted = ledgeline_core::pipeline::processed_journal(&parse(text), true);
    let checkpoints = Checkpoints::find(&lotted);
    let periods = check_periods(&lotted, &checkpoints);
    assert_eq!(periods[0].state, PeriodState::Matches);
}

#[test]
fn what_a_rule_generates_is_not_on_a_bank_statement() {
    let text = format!(
        "= expenses:food\n    (assets:bank:checking:budget)  *-1\n    (assets:bank:checking)  $1\n\n{MARCH}"
    );
    let auto = ledgeline_core::pipeline::processed_journal(&parse(&text), true);
    let checkpoints = Checkpoints::find(&auto);
    assert_eq!(
        check_periods(&auto, &checkpoints)[0].state,
        PeriodState::Matches
    );
}

#[test]
fn entries_without_marks_are_not_blamed_when_nothing_is_marked() {
    let unmarked = MARCH
        .replace("* Corner", "Corner")
        .replace("* Opening", "Opening");
    let text = format!("{unmarked}{}", entry("2026-03-20", "Bookshop", "-7.50"));
    let of = |text: &str, off: &str| {
        let journal = parse(text);
        let checkpoints = Checkpoints::find(&journal);
        causes(&journal, &checkpoints, 0, dec(off)).len()
    };
    assert_eq!(of(&text, "-7.50"), 1, "it is exactly the difference");
    assert_eq!(of(&text, "-1.00"), 0);
    // Cleared books: the one that isn't stands out, whatever the amount.
    let text = format!("{MARCH}{}", entry("2026-03-20", "Bookshop", "-7.50"));
    assert_eq!(of(&text, "-1.00"), 1);
}

/// Two real coffees a few days apart are not a cause when both are cleared and
/// the amount doesn't fit. A look-alike is named only as one.
#[test]
fn two_bank_rows_alike_are_two_payments() {
    let coffee = |date: &str, id: &str| entry(date, &format!("* Cafe Uno  ; id:{id}"), "-4.00");
    let text = format!(
        "{}{}",
        coffee("2026-03-10", "a1"),
        coffee("2026-03-11", "a2")
    );
    let text = format!("{text}{MARCH}").replace("statement:995.00", "statement:991.00");
    let journal = parse(&text);
    let checkpoints = Checkpoints::find(&journal);
    assert!(causes(&journal, &checkpoints, 0, dec("-4.00")).is_empty());
}

#[test]
fn books_with_no_statements_have_nothing_to_check() {
    let text = entry("2026-03-31", "Late fee", "-9.00");
    assert!(states(&text).is_empty());
    assert!(said(&text).is_empty());
}

/// hledger, asked as the docs tell people to, gives the figure checked here.
#[test]
fn hledger_gives_the_same_statement_figures() {
    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_none() {
        return;
    }
    let dir = tempfile::tempdir().expect("a folder");
    let file = dir.path().join("books.journal");
    std::fs::write(&file, format!("{MARCH}{APRIL}")).expect("written");
    for hledger in ["hledger", "hledger1"] {
        for (end, figure) in [("2026-04-01", "$995.00"), ("2026-05-01", "$975.00")] {
            let output = match Command::new(hledger)
                .args(["-n", "-f"])
                .arg(&file)
                .args([
                    "bal",
                    "assets:bank:checking",
                    "not:tag:outstanding",
                    "-N",
                    "-e",
                    end,
                ])
                .output()
            {
                Ok(output) => output,
                Err(_) if hledger == "hledger1" => continue,
                Err(error) => panic!("{hledger} runs: {error}"),
            };
            assert!(output.status.success());
            let said = String::from_utf8_lossy(&output.stdout);
            assert!(said.contains(figure), "{hledger} {end}: {said}");
        }
    }
}

// ---------------------------------------------------------------------------
// One pass gives what the rule gives
// ---------------------------------------------------------------------------

fn accounts() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        Just("assets:a"),
        Just("assets:a:b"),
        Just("assets:a:b:c"),
        Just("assets:ab"),
        Just("assets"),
    ]
}

fn tag() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => Just(String::new()),
        1 => (1u8..29).prop_map(|day| format!("  ; reconciled:2026-01-{day:02}")),
        1 => (1u8..29).prop_map(|day| format!("  ; outstanding:2026-01-{day:02}")),
        1 => (1u8..29).prop_map(|day| format!("  ; date:2026-01-{day:02}")),
        1 => Just("  ; reconciled:soon".to_string()),
    ]
}

fn posting() -> impl Strategy<Value = String> {
    let commodity = prop_oneof![Just("USD"), Just("EUR")];
    (1u8..29, accounts(), -50i32..50, commodity, tag()).prop_map(
        |(day, account, amount, commodity, tag)| {
            format!("2026-01-{day:02} e\n    ({account})  {amount} {commodity}{tag}\n\n")
        },
    )
}

fn close() -> impl Strategy<Value = String> {
    let commodity = prop_oneof![Just("USD"), Just("EUR")];
    (1u8..29, accounts(), commodity, any::<bool>(), any::<bool>()).prop_map(
        |(day, account, commodity, only, inclusive)| {
            let only = if only { ", only-tagged:" } else { "" };
            let sign = if inclusive { "=*" } else { "=" };
            format!(
                "2026-01-{day:02} s  ; reconciled:2026-01-{day:02}, statement:0{only}\n    \
                 {account}  0 {commodity} {sign} 0 {commodity}\n\n"
            )
        },
    )
}

proptest! {
    #[test]
    fn every_total_is_the_rule_added_up(
        postings in prop::collection::vec(posting(), 0..30),
        closes in prop::collection::vec(close(), 1..8),
    ) {
        let text = [postings, closes].concat().concat();
        let journal = parse(&text);
        let checkpoints = Checkpoints::find(&journal);
        let totals = checkpoints.statement_totals(&journal);
        for (checkpoint, total) in checkpoints.all().iter().zip(totals) {
            let expected = checkpoints.statement_total(&journal, checkpoint).expect("adds up");
            prop_assert_eq!(total, Some(expected), "{:?}\n{}", checkpoint, &text);
        }
    }
}

#[test]
fn an_account_nobody_reconciled_is_not_covered() {
    let journal = parse(MARCH);
    let checkpoints = Checkpoints::find(&journal);
    let usd = Commodity("$".into());
    assert!(checkpoints.latest("assets:bank", &usd).is_none());
    assert_eq!(
        checkpoints
            .latest("assets:bank:checking", &usd)
            .map(|c| &c.account),
        Some(&AccountName("assets:bank:checking".into()))
    );
}
