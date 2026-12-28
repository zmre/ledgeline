//! `register` on small invented journals. Every expectation is hledger
//! 2.0.99's `reg -O json` answer to the same journal and arguments
//! (checked 2026-12-20), one row per line: date, description, account (in
//! brackets when virtual) with its posting's own status, amount, running
//! total. A missing date or description is `-`; amounts are written as
//! commodity and number without trailing zeros, `0` for none.

use super::*;
use crate::commands::over;
use crate::report_options::{Command, FlagUse, flags, interpret};

const TODAY: &str = "2026-12-20";

/// `words`: long flags (`--monthly`, `--depth=1`) and query terms.
pub(crate) fn options(command: Command, words: &[&str]) -> ReportOptions {
    let (flag_words, query): (Vec<&str>, Vec<&str>) =
        words.iter().partition(|word| word.starts_with("--"));
    let flags: Vec<FlagUse> = flag_words
        .iter()
        .map(|word| {
            let long = word.trim_start_matches("--");
            let (name, value) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (long, None),
            };
            FlagUse {
                flag: flags::by_long(name).unwrap_or_else(|| panic!("--{name} is in FLAGS")),
                value,
            }
        })
        .collect();
    interpret(command, &flags, &query, TODAY).expect("options")
}

pub(crate) fn journal(text: &str) -> Journal {
    crate::parse::parse_journal(text, "t.journal").unwrap_or_else(|e| panic!("{e}"))
}

fn run(text: &str, words: &[&str]) -> Result<Vec<json::RegisterRow>, CommandError> {
    over(
        register,
        &[&journal(text)],
        &options(Command::Register, words),
    )
}

pub(crate) fn rows(text: &str, words: &[&str]) -> Vec<String> {
    run(text, words)
        .unwrap_or_else(|e| panic!("{e}"))
        .iter()
        .map(|row| {
            let posting = &row.posting;
            let account = match posting.kind {
                json::PostingKind::Real => posting.account.clone(),
                json::PostingKind::Virtual => format!("({})", posting.account),
                json::PostingKind::BalancedVirtual => format!("[{}]", posting.account),
            };
            let status = match posting.status {
                json::Status::Unmarked => "",
                json::Status::Pending => " !",
                json::Status::Cleared => " *",
            };
            format!(
                "{} | {} | {account}{status} | {} | {}",
                row.date.as_deref().unwrap_or("-"),
                row.description.as_deref().unwrap_or("-"),
                amounts(&posting.amount),
                amounts(&row.running)
            )
        })
        .collect()
}

pub(crate) fn amounts(amounts: &json::MixedAmount) -> String {
    let shown: Vec<String> = amounts
        .iter()
        .filter(|amount| !(amount.commodity.is_empty() && amount.quantity.is_zero()))
        .map(|amount| format!("{}{}", amount.commodity, number(amount.quantity)))
        .collect();
    if shown.is_empty() {
        "0".to_string()
    } else {
        shown.join(", ")
    }
}

fn number(quantity: Dec) -> String {
    let quantity = quantity.normalized();
    let digits = quantity.mantissa.unsigned_abs().to_string();
    let places = quantity.places as usize;
    let sign = if quantity.mantissa < 0 { "-" } else { "" };
    if places == 0 {
        return format!("{sign}{digits}");
    }
    let padded = format!("{digits:0>width$}", width = places + 1);
    let (whole, fraction) = padded.split_at(padded.len() - places);
    format!("{sign}{whole}.{fraction}")
}

const BOOKS: &str = "\
2026-01-01 opening
    assets:bank             $100.00
    equity:opening

2026-01-05 * grocer
    expenses:food            $20.50
    assets:bank

2026-01-20 ! (7) cafe
    expenses:food:coffee         $4
    ! assets:cash

2026-02-03 rent
    expenses:rent               $50
    * assets:bank

2026-02-10 nothing
    expenses:misc                $0
    assets:bank                  $0

2026-03-01 trip
    expenses:travel             €30
    assets:wallet              €-30
    (budget:travel)            €-30
";

#[test]
fn every_posting_with_a_running_total_and_zero_ones_hidden() {
    assert_eq!(
        rows(BOOKS, &[]),
        [
            "2026-01-01 | opening | assets:bank | $100 | $100",
            "- | - | equity:opening | $-100 | $0",
            "2026-01-05 | grocer | expenses:food | $20.5 | $20.5",
            "- | - | assets:bank | $-20.5 | $0",
            "2026-01-20 | cafe | expenses:food:coffee | $4 | $4",
            "- | - | assets:cash ! | $-4 | $0",
            "2026-02-03 | rent | expenses:rent | $50 | $50",
            "- | - | assets:bank * | $-50 | $0",
            "2026-03-01 | trip | expenses:travel | €30 | $0, €30",
            "- | - | assets:wallet | €-30 | $0, €0",
            "- | - | (budget:travel) | €-30 | $0, €-30",
        ]
    );
}

#[test]
fn empty_shows_zero_postings() {
    let rows = rows(BOOKS, &["--empty"]);
    assert_eq!(
        rows[8..10],
        [
            "2026-02-10 | nothing | expenses:misc | $0 | $0",
            "- | - | assets:bank | $0 | $0",
        ]
    );
    assert_eq!(rows.len(), 13);
}

#[test]
fn a_query_keeps_its_postings_and_related_their_siblings() {
    assert_eq!(
        rows(BOOKS, &["food"]),
        [
            "2026-01-05 | grocer | expenses:food | $20.5 | $20.5",
            "2026-01-20 | cafe | expenses:food:coffee | $4 | $24.5",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["food", "--related"]),
        [
            "2026-01-05 | grocer | assets:bank | $-20.5 | $-20.5",
            "2026-01-20 | cafe | assets:cash ! | $-4 | $-24.5",
        ]
    );
}

#[test]
fn historical_starts_from_the_balance_before_the_period() {
    assert_eq!(
        rows(BOOKS, &["assets", "--begin=2026-02-01", "--historical"]),
        [
            "2026-02-03 | rent | assets:bank * | $-50 | $25.5",
            "2026-03-01 | trip | assets:wallet | €-30 | $25.5, €-30",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["assets", "--begin=2026-02-01", "--cumulative"]),
        [
            "2026-02-03 | rent | assets:bank * | $-50 | $-50",
            "2026-03-01 | trip | assets:wallet | €-30 | $-50, €-30",
        ]
    );
}

#[test]
fn average_counts_the_postings_before_the_period_when_historical() {
    assert_eq!(
        rows(
            BOOKS,
            &["assets", "--begin=2026-02-01", "--historical", "--average"]
        ),
        [
            "2026-02-03 | rent | assets:bank * | $-50 | $6.375",
            "2026-02-10 | nothing | assets:bank | $0 | $5.1",
            "2026-03-01 | trip | assets:wallet | €-30 | $4.25, €-5",
        ]
    );
}

#[test]
fn monthly_sums_each_account_per_period() {
    assert_eq!(
        rows(BOOKS, &["--monthly"]),
        [
            "2026-01-01 | - | assets:bank | $79.5 | $79.5",
            "- | - | assets:cash | $-4 | $75.5",
            "- | - | equity:opening | $-100 | $-24.5",
            "- | - | expenses:food | $20.5 | $-4",
            "- | - | expenses:food:coffee | $4 | $0",
            "2026-02-01 | - | assets:bank | $-50 | $-50",
            "- | - | expenses:rent | $50 | $0",
            "2026-03-01 | - | assets:wallet | €-30 | $0, €-30",
            "- | - | budget:travel | €-30 | $0, €-60",
            "- | - | expenses:travel | €30 | $0, €-30",
        ]
    );
}

#[test]
fn monthly_with_empty_keeps_zero_sums() {
    assert_eq!(
        rows(BOOKS, &["--monthly", "--empty"])[5..8],
        [
            "2026-02-01 | - | assets:bank | $-50 | $-50",
            "- | - | expenses:misc | $0 | $-50",
            "- | - | expenses:rent | $50 | $0",
        ]
    );
}

#[test]
fn monthly_average_is_over_the_rows_shown() {
    assert_eq!(
        rows(BOOKS, &["--monthly", "--average"]),
        [
            "2026-01-01 | - | assets:bank | $79.5 | $79.5",
            "- | - | assets:cash | $-4 | $37.75",
            "- | - | equity:opening | $-100 | $-8.1666666667",
            "- | - | expenses:food | $20.5 | $-1",
            "- | - | expenses:food:coffee | $4 | $0",
            "2026-02-01 | - | assets:bank | $-50 | $-8.3333333333",
            "- | - | expenses:misc | $0 | $-7.1428571429",
            "- | - | expenses:rent | $50 | $0",
            "2026-03-01 | - | assets:wallet | €-30 | $0, €-3.3333333333",
            "- | - | budget:travel | €-30 | $0, €-6",
            "- | - | expenses:travel | €30 | $0, €-2.7272727273",
        ]
    );
}

#[test]
fn depth_clips_accounts_and_summaries_merge_under_the_clipped_name() {
    assert_eq!(
        rows(BOOKS, &["--monthly", "--depth=1"]),
        [
            "2026-01-01 | - | assets | $75.5 | $75.5",
            "- | - | equity | $-100 | $-24.5",
            "- | - | expenses | $24.5 | $0",
            "2026-02-01 | - | assets | $-50 | $-50",
            "- | - | expenses | $50 | $0",
            "2026-03-01 | - | assets | €-30 | $0, €-30",
            "- | - | budget | €-30 | $0, €-60",
            "- | - | expenses | €30 | $0, €-30",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--depth=1"])[8..],
        [
            "2026-03-01 | trip | expenses | €30 | $0, €30",
            "- | - | assets | €-30 | $0, €0",
            "- | - | (budget) | €-30 | $0, €-30",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--quarterly", "--depth=0"]),
        ["2026-01-01 | - | ... | $0, €-30 | $0, €-30"]
    );
}

#[test]
fn a_period_with_an_interval_runs_from_the_begin_date_and_to_the_whole_last_period() {
    assert_eq!(
        rows(BOOKS, &["--monthly", "--begin=2026-01-15", "assets:bank"]),
        ["2026-01-15 | - | assets:bank | $-50 | $-50"]
    );
    assert_eq!(
        rows(BOOKS, &["--monthly", "--end=2026-01-10"]),
        [
            "2026-01-01 | - | assets:bank | $79.5 | $79.5",
            "- | - | assets:cash | $-4 | $75.5",
            "- | - | equity:opening | $-100 | $-24.5",
            "- | - | expenses:food | $20.5 | $-4",
            "- | - | expenses:food:coffee | $4 | $0",
        ]
    );
}

#[test]
fn invert_flips_amounts_and_totals() {
    assert_eq!(
        rows(BOOKS, &["--invert", "assets"]),
        [
            "2026-01-01 | opening | assets:bank | $-100 | $-100",
            "2026-01-05 | grocer | assets:bank | $20.5 | $-79.5",
            "2026-01-20 | cafe | assets:cash ! | $4 | $-75.5",
            "2026-02-03 | rent | assets:bank * | $50 | $-25.5",
            "2026-03-01 | trip | assets:wallet | €30 | $-25.5, €30",
        ]
    );
}

#[test]
fn status_flags_match_the_effective_status_and_show_the_postings_own() {
    assert_eq!(
        rows(BOOKS, &["--cleared"]),
        [
            "2026-01-05 | grocer | expenses:food | $20.5 | $20.5",
            "- | - | assets:bank | $-20.5 | $0",
            "2026-02-03 | rent | assets:bank * | $-50 | $-50",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--unmarked"]),
        [
            "2026-01-01 | opening | assets:bank | $100 | $100",
            "- | - | equity:opening | $-100 | $0",
            "2026-02-03 | rent | expenses:rent | $50 | $50",
            "2026-03-01 | trip | expenses:travel | €30 | $50, €30",
            "- | - | assets:wallet | €-30 | $50, €0",
            "- | - | (budget:travel) | €-30 | $50, €-30",
        ]
    );
    assert_eq!(rows(BOOKS, &["--real"]).len(), 10);
}

#[test]
fn amount_terms_keep_the_matching_part_of_each_posting() {
    assert_eq!(
        rows(BOOKS, &["cur:€"]),
        [
            "2026-03-01 | trip | expenses:travel | €30 | €30",
            "- | - | assets:wallet | €-30 | €0",
            "- | - | (budget:travel) | €-30 | €-30",
        ]
    );
    let big = rows(BOOKS, &["amt:>10"]);
    assert_eq!(big.len(), 9);
    assert!(!big.iter().any(|row| row.contains("cafe")));
}

#[test]
fn pivot_on_the_description_names_each_row_by_it() {
    assert_eq!(
        rows(BOOKS, &["--pivot=desc", "expenses"]),
        [
            "2026-01-05 | grocer | grocer | $20.5 | $20.5",
            "2026-01-20 | cafe | cafe | $4 | $24.5",
            "2026-02-03 | rent | rent | $50 | $74.5",
            "2026-03-01 | trip | trip | €30 | $74.5, €30",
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
fn a_posting_date_places_the_posting_on_its_own_day() {
    assert_eq!(
        rows(DATED, &[]),
        [
            "2026-01-02 | card | expenses:books | $12 | $12",
            "2026-01-05 | shop | expenses:books | $3 | $15",
            "- | - | liabilities:card | $-3 | $12",
            "2026-01-10 | card | liabilities:card | $-12 | $0",
        ]
    );
    assert_eq!(
        rows(DATED, &["--begin=2026-01-03", "--historical", "books"]),
        ["2026-01-05 | shop | expenses:books | $3 | $15"]
    );
    assert_eq!(
        rows(DATED, &["--monthly", "--end=2026-01-04"]),
        [
            "2026-01-01 | - | expenses:books | $15 | $15",
            "- | - | liabilities:card | $-15 | $0",
        ]
    );
}

/// Secondary dates on entries and on a posting, one moving each entry to
/// another month, and a posting dated on its own.
pub(crate) const SECONDARY: &str = "\
2026-01-10=2026-02-05 late
    expenses:a       $1
    assets:b

2026-01-20 plain
    expenses:a       $2
    assets:b

2026-02-01=2026-01-15 early
    expenses:a       $4  ; date2: 2026-03-03
    assets:b

2026-02-10 dated
    expenses:a       $8  ; date: 2026-02-12
    assets:b
";

#[test]
fn date2_orders_shows_and_selects_by_secondary_dates() {
    assert_eq!(
        rows(SECONDARY, &["--date2", "expenses"]),
        [
            "2026-01-20 | plain | expenses:a | $2 | $2",
            "2026-02-05 | late | expenses:a | $1 | $3",
            "2026-02-12 | dated | expenses:a | $8 | $11",
            "2026-03-03 | early | expenses:a | $4 | $15",
        ]
    );
    assert_eq!(
        rows(
            SECONDARY,
            &["--date2", "--begin=2026-02-01", "--historical", "expenses"]
        ),
        [
            "2026-02-05 | late | expenses:a | $1 | $3",
            "2026-02-12 | dated | expenses:a | $8 | $11",
            "2026-03-03 | early | expenses:a | $4 | $15",
        ]
    );
    assert_eq!(
        rows(SECONDARY, &["--date2", "date:2026-02", "expenses"]),
        [
            "2026-02-05 | late | expenses:a | $1 | $1",
            "2026-02-12 | dated | expenses:a | $8 | $9",
        ]
    );
    assert_eq!(
        rows(SECONDARY, &["--date2", "--monthly", "expenses"]),
        [
            "2026-01-01 | - | expenses:a | $2 | $2",
            "2026-02-01 | - | expenses:a | $9 | $11",
            "2026-03-01 | - | expenses:a | $4 | $15",
        ]
    );
    assert_eq!(
        rows(
            SECONDARY,
            &["--date2", "--monthly", "--end=2026-02-01", "expenses"]
        ),
        ["2026-01-01 | - | expenses:a | $2 | $2"]
    );
}

#[test]
fn the_secondary_date_column_stays_empty() {
    let rows = run(BOOKS, &["--monthly"]).expect("register");
    assert!(rows.iter().all(|row| row.date2.is_none()));
}

/// The span selects by secondary dates, the rows stay in primary date
/// order, and every row from the first in the span on is listed, even one
/// whose dates are both before it ("plain"). Checked on hledger 2.0.99,
/// 2026-12-21.
#[test]
fn a_date2_term_selects_by_secondary_dates_from_the_first_row_in_its_span() {
    assert_eq!(
        rows(SECONDARY, &["date2:2026-02", "expenses"]),
        [
            "2026-01-10 | late | expenses:a | $1 | $1",
            "2026-01-20 | plain | expenses:a | $2 | $3",
            "2026-02-12 | dated | expenses:a | $8 | $11",
        ]
    );
    // With a primary date term too, the span selects by primary dates.
    assert_eq!(
        rows(SECONDARY, &["--period=2026-01", "date2:2026-01", "assets"]),
        [
            "2026-01-10 | late | assets:b | $-1 | $-1",
            "2026-01-20 | plain | assets:b | $-2 | $-3",
        ]
    );
}

/// A `date2:` term alone leaves the primary dates open, so `end` values on
/// the journal's last day; with `--date2` it bounds the report. Checked on
/// hledger 2.0.99, 2026-12-27.
#[test]
fn a_date2_term_alone_values_at_the_journals_end() {
    let books = "\
P 2026-01-01 EUR $1
P 2026-05-01 EUR $5

2026-01-05=2026-01-06 trip
    expenses:a   1 EUR
    assets:b

2026-02-20=2026-06-01 later
    expenses:a   1 EUR
    assets:b
";
    let query = ["--market", "date2:2026-01", "expenses"];
    assert_eq!(
        rows(books, &query),
        ["2026-01-05 | trip | expenses:a | $5 | $5"]
    );
    assert_eq!(
        rows(books, &[&query[..], &["--date2"]].concat()),
        ["2026-01-06 | trip | expenses:a | $1 | $1"]
    );
}
