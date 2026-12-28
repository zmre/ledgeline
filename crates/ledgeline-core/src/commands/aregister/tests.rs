//! `aregister` on small invented journals. Every expectation is hledger
//! 2.0.99's `areg -O json` answer to the same journal and arguments
//! (checked 2026-12-20), one row per line: the date and description the
//! row shows, the other accounts (after `split` when hledger marks the row
//! split), the change and the balance.

use super::*;
use crate::commands::over;
use crate::commands::register::tests::{SECONDARY, amounts, journal, options};
use crate::report_options::Command;

fn run(text: &str, words: &[&str]) -> Result<Vec<json::AregisterRow>, CommandError> {
    over(
        aregister,
        &[&journal(text)],
        &options(Command::Aregister, words),
    )
}

fn rows(text: &str, words: &[&str]) -> Vec<String> {
    run(text, words)
        .unwrap_or_else(|e| panic!("{e}"))
        .iter()
        .map(|row| {
            format!(
                "{} | {} | {}{} | {} | {}",
                row.transaction.date,
                row.transaction.description,
                if row.split { "split " } else { "" },
                row.other_accounts.join(", "),
                amounts(&row.change),
                amounts(&row.balance)
            )
        })
        .collect()
}

const BOOKS: &str = "\
2026-01-01 opening
    assets:bank             $100.00
    equity:opening

2026-01-05 split lunch
    expenses:food            $15
    expenses:tips             $3
    assets:bank

2026-01-20 move
    assets:bank:savings      $40
    assets:bank

2026-02-03 rent
    expenses:rent            $50
    assets:bank

2026-02-10 nothing
    expenses:misc             $0
    assets:bank               $0

2026-03-01 fund
    (budget:food)            $-10
    assets:bank               $10
    income:gift
";

const BANK: [&str; 4] = [
    "2026-01-01 | opening | equity:opening | $100 | $100",
    "2026-01-05 | split lunch | split expenses:food, expenses:tips | $-18 | $82",
    "2026-02-03 | rent | expenses:rent | $-50 | $32",
    "2026-03-01 | fund | split income:gift | $10 | $42",
];

#[test]
fn each_transaction_seen_from_the_account_and_its_subaccounts() {
    assert_eq!(rows(BOOKS, &["assets:bank"]), BANK);
}

#[test]
fn the_pattern_picks_the_alphabetically_first_matching_account() {
    assert_eq!(rows(BOOKS, &["bank"]), BANK);
    assert_eq!(
        rows(BOOKS, &["food"]),
        ["2026-03-01 | fund | split assets:bank, income:gift | $-10 | $-10"]
    );
    assert_eq!(
        rows(BOOKS, &["assets:bank:savings"]),
        ["2026-01-20 | move | assets:bank | $40 | $40"]
    );
}

#[test]
fn zero_changes_are_hidden_unless_empty() {
    assert_eq!(
        rows(BOOKS, &["assets:bank", "--empty"]),
        [
            BANK[0],
            BANK[1],
            "2026-01-20 | move | assets:bank:savings, assets:bank | $0 | $82",
            BANK[2],
            "2026-02-10 | nothing | expenses:misc | $0 | $32",
            BANK[3],
        ]
    );
}

#[test]
fn the_balance_is_historical_unless_cumulative() {
    assert_eq!(
        rows(BOOKS, &["assets:bank", "--begin=2026-02-01"]),
        BANK[2..]
    );
    assert_eq!(
        rows(
            BOOKS,
            &["assets:bank", "--begin=2026-02-01", "--cumulative"]
        ),
        [
            "2026-02-03 | rent | expenses:rent | $-50 | $-50",
            "2026-03-01 | fund | split income:gift | $10 | $-40",
        ]
    );
}

#[test]
fn invert_flips_changes_and_balances() {
    assert_eq!(
        rows(BOOKS, &["assets:bank", "--invert"]),
        [
            "2026-01-01 | opening | equity:opening | $-100 | $-100",
            "2026-01-05 | split lunch | split expenses:food, expenses:tips | $18 | $-82",
            "2026-02-03 | rent | expenses:rent | $50 | $-32",
            "2026-03-01 | fund | split income:gift | $-10 | $-42",
        ]
    );
}

#[test]
fn average_runs_over_every_transaction_zero_ones_included() {
    assert_eq!(
        rows(BOOKS, &["assets:bank", "--average"]),
        [
            "2026-01-01 | opening | equity:opening | $100 | $100",
            "2026-01-05 | split lunch | split expenses:food, expenses:tips | $-18 | $41",
            "2026-01-20 | move | assets:bank:savings, assets:bank | $0 | $27.3333333333",
            "2026-02-03 | rent | expenses:rent | $-50 | $8",
            "2026-02-10 | nothing | expenses:misc | $0 | $6.4",
            "2026-03-01 | fund | split income:gift | $10 | $7",
        ]
    );
}

#[test]
fn intervals_and_depth_change_nothing() {
    assert_eq!(rows(BOOKS, &["assets:bank", "--monthly"]), BANK);
    assert_eq!(rows(BOOKS, &["assets:bank", "--depth=1"]), BANK);
}

#[test]
fn a_query_after_the_account_narrows_the_other_side() {
    assert_eq!(
        rows(BOOKS, &["assets:bank", "food"]),
        [
            "2026-01-05 | split lunch | expenses:food | $-15 | $-15",
            "2026-03-01 | fund | budget:food | $10 | $-5",
        ]
    );
}

const DATED: &str = "\
2026-01-10 card
    expenses:books       $12  ; date: 2026-01-02
    liabilities:card

2026-01-05 shop
    expenses:books        $3
    liabilities:card
";

#[test]
fn a_posting_date_in_the_account_dates_the_row() {
    assert_eq!(
        rows(DATED, &["books"]),
        [
            "2026-01-02 | card | liabilities:card | $12 | $12",
            "2026-01-05 | shop | liabilities:card | $3 | $15",
        ]
    );
    assert_eq!(
        rows(DATED, &["card"]),
        [
            "2026-01-05 | shop | expenses:books | $-3 | $-3",
            "2026-01-10 | card | expenses:books | $-12 | $-15",
        ]
    );
}

/// hledger counts the dated posting in the balance before the period and
/// again, through the other side, on its transaction's own date.
#[test]
fn a_posting_dated_before_the_period_counts_twice_as_hledger_does() {
    assert_eq!(
        rows(DATED, &["books", "--begin=2026-01-03"]),
        [
            "2026-01-05 | shop | liabilities:card | $3 | $15",
            "2026-01-10 | card | liabilities:card | $12 | $27",
        ]
    );
    assert_eq!(
        rows(DATED, &["card", "--begin=2026-01-06"]),
        ["2026-01-10 | card | liabilities:card | $-12 | $-15"]
    );
}

#[test]
fn date2_dates_and_orders_rows_by_secondary_dates() {
    let text = SECONDARY;
    assert_eq!(
        rows(text, &["expenses", "--date2"]),
        [
            "2026-01-20 | plain | assets:b | $2 | $2",
            "2026-02-05 | late | assets:b | $1 | $3",
            "2026-02-12 | dated | assets:b | $8 | $11",
            "2026-03-03 | early | assets:b | $4 | $15",
        ]
    );
    assert_eq!(
        rows(text, &["assets", "--date2"]),
        [
            "2026-01-15 | early | expenses:a | $-4 | $-4",
            "2026-01-20 | plain | expenses:a | $-2 | $-6",
            "2026-02-05 | late | expenses:a | $-1 | $-7",
            "2026-02-10 | dated | expenses:a | $-8 | $-15",
        ]
    );
}

/// With `--date2`, `-b` selects postings by both kinds of date: "early"
/// shows through its expense posting (both dates in the period), dated by
/// its secondary date, as the account's posting isn't selected. The
/// balance brought forward is the postings before `-b` by secondary date.
/// Checked on hledger 2.0.99, 2026-12-21.
#[test]
fn date2_with_a_period_selects_by_both_kinds_of_date() {
    let rows_from_feb = [
        "2026-01-15 | early | expenses:a | $-4 | $-10",
        "2026-02-10 | dated | expenses:a | $-8 | $-18",
    ];
    assert_eq!(
        rows(SECONDARY, &["assets", "--date2", "--begin=2026-02-01"]),
        rows_from_feb
    );
    // A `date:` term reads primary dates only, here leaving the rows as
    // they were.
    assert_eq!(
        rows(
            SECONDARY,
            &[
                "assets",
                "--date2",
                "--begin=2026-02-01",
                "date:2026-01..2026-03"
            ]
        ),
        rows_from_feb
    );
}

#[test]
fn status_flags_pick_postings_by_their_effective_status() {
    let text = "\
2026-01-05 * grocer
    expenses:food            $20.50
    assets:bank

2026-01-20 ! cafe
    expenses:food:coffee         $4
    ! assets:cash

2026-02-03 rent
    expenses:rent               $50
    * assets:bank
";
    assert_eq!(
        rows(text, &["assets", "--cleared"]),
        [
            "2026-01-05 | grocer | expenses:food | $-20.5 | $-20.5",
            "2026-02-03 | rent | assets:bank | $-50 | $-70.5",
        ]
    );
    assert_eq!(
        rows(text, &["food", "--pending"]),
        ["2026-01-20 | cafe | assets:cash | $4 | $4"]
    );
}

#[test]
fn an_account_pattern_is_required_and_must_match() {
    match run(BOOKS, &[]) {
        Err(CommandError::Invalid(message)) => assert_eq!(
            message,
            "aregister needs an ACCTPAT argument to select an account.\n\
             Please provide an account name or a (case-insensitive, infix, regexp) pattern."
        ),
        other => panic!("no pattern should be refused, got {other:?}"),
    }
    match run(BOOKS, &["nomatch"]) {
        Err(CommandError::Invalid(message)) => assert_eq!(
            message,
            "aregister needs an ACCTPAT argument to select an account, \
             but \"nomatch\" did not match any account."
        ),
        other => panic!("an unknown account should be refused, got {other:?}"),
    }
}

/// Marked entries and a virtual one, for `status:` and `real:` terms.
const MARKED: &str = "\
2026-01-01 * opening
    assets:bank             $100
    equity:opening

2026-01-05 lunch
    expenses:food            $15
    * assets:bank

2026-01-20 ! move
    assets:bank:savings      $40
    assets:bank

2026-02-03 rent
    expenses:rent            $50
    assets:bank

2026-03-01 fund
    [assets:bank]            $10
    [income:gift]
";

/// Positive `status:` and `real:` terms narrow the account's postings that
/// pick the transactions, as the flags do; negated ones don't. Each row
/// then shows the postings every term selects.
#[test]
fn status_and_real_terms_pick_by_the_accounts_own_postings() {
    let cleared = [
        "2026-01-01 | opening | equity:opening | $100 | $100",
        "2026-01-05 | lunch | assets:bank | $-15 | $85",
    ];
    assert_eq!(rows(MARKED, &["assets:bank", "status:*"]), cleared);
    // Status terms are ORed: the pending move is picked, and hidden for
    // changing nothing.
    assert_eq!(
        rows(MARKED, &["assets:bank", "status:*", "status:!"]),
        cleared
    );
    assert_eq!(
        rows(MARKED, &["assets:bank", "not:status:*"]),
        [
            "2026-01-05 | lunch | expenses:food | $-15 | $-15",
            "2026-02-03 | rent | expenses:rent | $-50 | $-65",
            "2026-03-01 | fund | income:gift | $10 | $-55",
        ]
    );
    let virtual_only = ["2026-03-01 | fund | income:gift | $10 | $10"];
    assert_eq!(rows(MARKED, &["assets:bank", "real:0"]), virtual_only);
    assert_eq!(rows(MARKED, &["assets:bank", "not:real:1"]), virtual_only);
    assert!(rows(MARKED, &["assets:bank", "--pending", "status:*"]).is_empty());
    assert_eq!(
        rows(MARKED, &["assets:bank", "status:*", "--begin=2026-01-02"]),
        ["2026-01-05 | lunch | assets:bank | $-15 | $85"]
    );
}

/// A purchase abroad and a share purchase, for queries that read amounts.
const PRICED: &str = "\
P 2026-01-01 EUR $1.25

2026-01-05 lunch
    expenses:food      10 EUR
    assets:bank

2026-01-06 shares
    assets:stock       2 AAPL @ $50
    assets:bank    $-100
";

/// `cur:` and `amt:` pick amounts as written. Negated ones and `find:` read
/// the amounts the report shows: valued, at cost with `-B`, and without
/// their costs. Checked on hledger 2.0.99, 2026-12-27.
#[test]
fn a_query_reads_the_amounts_the_report_shows() {
    let lunch = "2026-01-05 | lunch | expenses:food | $-12.5 | $-12.5";
    let shares = "2026-01-06 | shares | assets:bank | AAPL2 | AAPL2";
    assert_eq!(
        rows(PRICED, &["bank", "not:cur:EUR", "--exchange=$"]),
        [
            lunch,
            "2026-01-06 | shares | assets:stock | $-100 | $-112.5"
        ]
    );
    assert_eq!(
        rows(PRICED, &["bank", "find:12.5", "--exchange=$"]),
        [lunch]
    );
    assert_eq!(rows(PRICED, &["bank", "cur:EUR", "--exchange=$"]), [lunch]);
    // Not in EUR nor on food: the `cur:` term only picks amounts.
    assert_eq!(rows(PRICED, &["bank", "expr:cur:EUR or food"]).len(), 2);
    assert!(rows(PRICED, &["stock", r"not:cur:\$", "--cost"]).is_empty());
    assert!(rows(PRICED, &["stock", "find:@"]).is_empty());
    assert_eq!(rows(PRICED, &["stock", "not:find:@"]), [shares]);
}

/// `any:` and `all:` read the entry as it was read: every posting, its own
/// amounts and costs, and no `--infer-equity` postings. Checked on hledger
/// 2.0.99, 2026-12-27.
#[test]
fn any_and_all_read_the_entry_as_written() {
    let euros = ["2026-01-05 | lunch | expenses:food | EUR-10 | EUR-10"];
    assert_eq!(rows(PRICED, &["bank", "cur:EUR", "any:expenses"]), euros);
    assert_eq!(rows(PRICED, &["bank", "cur:EUR", "any:bank"]), euros);
    assert!(rows(PRICED, &["bank", "cur:EUR", "any:stock"]).is_empty());
    assert_eq!(
        rows(PRICED, &["bank", "any:cur:EUR", "--exchange=$"]),
        ["2026-01-05 | lunch | expenses:food | $-12.5 | $-12.5"]
    );
    assert_eq!(
        rows(PRICED, &["stock", "any:find:@"]),
        ["2026-01-06 | shares | assets:bank | AAPL2 | AAPL2"]
    );
    assert!(rows(PRICED, &["stock", "any:equity", "--infer-equity"]).is_empty());
    assert_eq!(
        rows(PRICED, &["stock", "all:not equity", "--infer-equity"]).len(),
        1
    );
}
