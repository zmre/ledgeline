//! The compound statements on small invented journals. Every expectation
//! is hledger 2.0.99's `-O json` answer to the same journal and arguments
//! (checked 2026-12-20): the title after `#`, each section after `==`, its
//! rows as `name: cells | … ; total ; average` (numbers without trailing
//! zeros, `0` for no amount), its totals row as `=`, then the net row.

use super::*;
use crate::Dec;
use crate::commands::over;
use crate::report_options::{FlagUse, flags, interpret};

const TODAY: &str = "2026-12-20";

/// `words`: long flags (`--tree`, `--depth=1`) and query terms.
fn run(text: &str, command: Command, words: &[&str]) -> Result<Answer, CommandError> {
    let journal = crate::parse::parse_journal(text, "t.journal").unwrap_or_else(|e| panic!("{e}"));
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
    let options = interpret(command, &flags, &query, TODAY).expect("options");
    super::super::run(&[&journal], &options)
}

fn lines(text: &str, command: Command, words: &[&str]) -> Vec<String> {
    let Answer::Compound(report) = run(text, command, words).unwrap_or_else(|e| panic!("{e}"))
    else {
        panic!("not a compound report");
    };
    let row = |name: &str, row: &json::PeriodicRow| {
        let cells: Vec<String> = row.amounts.iter().map(amounts).collect();
        format!(
            "{name}: {} ; {} ; {}",
            cells.join(" | "),
            amounts(&row.total),
            amounts(&row.average)
        )
    };
    let mut out = vec![format!("# {}", report.title)];
    for sub in &report.subreports {
        out.push(format!("== {}", sub.title));
        out.extend(
            sub.report
                .rows
                .iter()
                .map(|r| row(r.name.as_deref().unwrap_or_default(), r)),
        );
        out.push(row("=", &sub.report.totals));
    }
    out.push(row("Net", &report.totals));
    out
}

fn amounts(amounts: &json::MixedAmount) -> String {
    if amounts.is_empty() {
        return "0".to_string();
    }
    amounts
        .iter()
        .map(|amount| format!("{}{}", amount.commodity, number(amount.quantity)))
        .collect::<Vec<_>>()
        .join(", ")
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
account assets:bank:checking   ; type: C
account liabilities:card       ; entity: home
account revenues:salary        ; entity: work
account expenses:rent

2026-01-02 opening
    assets:bank:checking    $500.00
    assets:bank:savings     $1,000.00
    equity:opening

2026-01-05 pay
    assets:bank:checking    $2,000.00
    revenues:salary

2026-01-07 rent
    expenses:rent           $900.00
    assets:bank:checking

2026-02-03 card
    expenses:food           $60.00
    expenses:fun            $40.00
    liabilities:card

2026-02-20 loan
    assets:bank:checking    $300.00
    liabilities:loan

2026-03-01 interest
    assets:bank:savings     $5.00
    revenues:interest
";

#[test]
fn a_balance_sheet_shows_liabilities_positive_and_takes_them_from_the_net() {
    assert_eq!(
        lines(BOOKS, Command::BalanceSheet, &[]),
        [
            "# Balance Sheet 2026-03-01",
            "== Assets",
            "assets:bank:checking: $1900 ; $1900 ; $1900",
            "assets:bank:savings: $1005 ; $1005 ; $1005",
            "=: $2905 ; $2905 ; $2905",
            "== Liabilities",
            "liabilities:card: $100 ; $100 ; $100",
            "liabilities:loan: $300 ; $300 ; $300",
            "=: $400 ; $400 ; $400",
            "Net: $2505 ; $2505 ; $2505",
        ]
    );
}

#[test]
fn with_equity_revenues_and_expenses_are_retained_earnings_and_the_net_is_zero() {
    assert_eq!(
        lines(BOOKS, Command::BalanceSheetEquity, &[]),
        [
            "# Balance Sheet With Equity 2026-03-01",
            "== Assets",
            "assets:bank:checking: $1900 ; $1900 ; $1900",
            "assets:bank:savings: $1005 ; $1005 ; $1005",
            "=: $2905 ; $2905 ; $2905",
            "== Liabilities",
            "liabilities:card: $100 ; $100 ; $100",
            "liabilities:loan: $300 ; $300 ; $300",
            "=: $400 ; $400 ; $400",
            "== Equity",
            "equity:opening: $1500 ; $1500 ; $1500",
            "equity:retained earnings: $1005 ; $1005 ; $1005",
            "=: $2505 ; $2505 ; $2505",
            "Net: $0 ; $0 ; $0",
        ]
    );
}

#[test]
fn a_count_is_positive_in_every_section_added_up_and_retains_nothing() {
    assert_eq!(
        lines(BOOKS, Command::BalanceSheetEquity, &["--count"]),
        [
            "# Balance Sheet With Equity 2026-03-01",
            "== Assets",
            "assets:bank:checking: 4 ; 4 ; 4",
            "assets:bank:savings: 2 ; 2 ; 2",
            "=: 6 ; 6 ; 6",
            "== Liabilities",
            "liabilities:card: 1 ; 1 ; 1",
            "liabilities:loan: 1 ; 1 ; 1",
            "=: 2 ; 2 ; 2",
            "== Equity",
            "equity:opening: 1 ; 1 ; 1",
            "=: 1 ; 1 ; 1",
            "Net: 9 ; 9 ; 9",
        ]
    );
}

#[test]
fn an_income_statement_shows_revenues_positive_and_takes_expenses_away() {
    assert_eq!(
        lines(BOOKS, Command::IncomeStatement, &["--monthly"]),
        [
            "# Monthly Income Statement 2026Q1",
            "== Revenues",
            "revenues:salary: $2000 | 0 | 0 ; $2000 ; $666.6666666667",
            "revenues:interest: 0 | 0 | $5 ; $5 ; $1.6666666667",
            "=: $2000 | 0 | $5 ; $2005 ; $668.3333333333",
            "== Expenses",
            "expenses:rent: $900 | 0 | 0 ; $900 ; $300",
            "expenses:food: 0 | $60 | 0 ; $60 ; $20",
            "expenses:fun: 0 | $40 | 0 ; $40 ; $13.3333333333",
            "=: $900 | $100 | 0 ; $1000 ; $333.3333333333",
            "Net: $1100 | $-100 | $5 ; $1005 ; $335",
        ]
    );
}

/// `assets:bank:savings` is Cash by its name although only `checking`
/// declares Cash (hledger stops that guess, and leaves savings out).
#[test]
fn a_cashflow_reads_cash_accounts_only() {
    assert_eq!(
        lines(BOOKS, Command::Cashflow, &["--monthly"]),
        [
            "# Monthly Cashflow Statement 2026Q1",
            "== Cash flows",
            "assets:bank:checking: $1600 | $300 | 0 ; $1900 ; $633.3333333333",
            "assets:bank:savings: $1000 | 0 | $5 ; $1005 ; $335",
            "=: $2600 | $300 | $5 ; $2905 ; $968.3333333333",
            "Net: $2600 | $300 | $5 ; $2905 ; $968.3333333333",
        ]
    );
}

/// Liabilities are negative in the journal: sorted as written, the card
/// would come first.
#[test]
fn sorting_by_amount_puts_the_largest_shown_amount_first_in_every_section() {
    let sorted = lines(BOOKS, Command::BalanceSheet, &["--sort-amount"]);
    assert_eq!(
        sorted[5..8],
        [
            "== Liabilities",
            "liabilities:loan: $300 ; $300 ; $300",
            "liabilities:card: $100 ; $100 ; $100",
        ]
    );
}

#[test]
fn percentages_are_of_each_section_and_the_net_adds_its_totals_and_averages() {
    assert_eq!(
        lines(BOOKS, Command::BalanceSheet, &["--monthly", "--percent"]),
        [
            "# Monthly Balance Sheet 2026-01-31..2026-03-31",
            "== Assets",
            "assets:bank:checking: %61.5384615385 | %65.5172413793 | %65.404475043 ; \
             %65.404475043 ; %64.247471743",
            "assets:bank:savings: %38.4615384615 | %34.4827586207 | %34.595524957 ; \
             %34.595524957 ; %35.752528257",
            "=: %100 | %100 | %100 ; %100 ; %100",
            "== Liabilities",
            "liabilities:card: %0 | %25 | %25 ; %25 ; %25",
            "liabilities:loan: %0 | %75 | %75 ; %75 ; %75",
            "=: %0 | %100 | %100 ; %100 ; %100",
            "Net: %100 | %0 | %0 ; %0 ; %0",
        ]
    );
}

#[test]
fn a_flag_that_chooses_the_accumulation_is_named_in_the_title() {
    let title = |command, words: &[&str]| lines(BOOKS, command, words)[0].clone();
    assert_eq!(
        title(Command::BalanceSheet, &["--monthly", "--change"]),
        "# Monthly Balance Sheet 2026Q1 (Balance Changes)"
    );
    assert_eq!(
        title(Command::BalanceSheet, &["--historical"]),
        "# Balance Sheet 2026-03-01 (Historical Ending Balances)"
    );
    assert_eq!(
        title(Command::IncomeStatement, &["--historical"]),
        "# Income Statement 2026-03-01 (Historical Ending Balances)"
    );
    assert_eq!(
        title(Command::BalanceSheet, &["--quarterly"]),
        "# Quarterly Balance Sheet 2026-03-31"
    );
    assert_eq!(
        title(Command::IncomeStatement, &[]),
        "# Income Statement 2026-01-02..2026-03-01"
    );
}

#[test]
fn a_report_with_no_days_has_no_dates_in_its_title() {
    let title = |command, words: &[&str]| lines(BOOKS, command, words)[0].clone();
    assert_eq!(
        title(Command::BalanceSheet, &["--begin=2027-01-01"]),
        "# Balance Sheet "
    );
    assert_eq!(
        title(Command::IncomeStatement, &["--end=2025-01-01"]),
        "# Income Statement .."
    );
}

#[test]
fn the_title_names_the_interval_as_hledger_does() {
    let word = |unit, every| interval_word(Some(ReportInterval::Every { unit, every }));
    assert_eq!(interval_word(None), None);
    assert_eq!(word(Interval::Weekly, 2), Some("Biweekly"));
    assert_eq!(word(Interval::Monthly, 3), Some("Quarterly"));
    assert_eq!(word(Interval::Quarterly, 2), Some("Half-yearly"));
    assert_eq!(word(Interval::Monthly, 12), Some("Yearly"));
    assert_eq!(word(Interval::Yearly, 2), Some("Biennial"));
    assert_eq!(
        interval_word(Some(ReportInterval::MonthDay(15))),
        Some("Periodic")
    );
    // Checked: `every 7 days`, `every 4 quarters`, `every 24 months`.
    assert_eq!(word(Interval::Daily, 7), Some("Periodic"));
    assert_eq!(word(Interval::Quarterly, 4), Some("Periodic"));
    assert_eq!(word(Interval::Monthly, 24), Some("Periodic"));
}

#[test]
fn a_span_is_shown_as_the_calendar_period_it_is() {
    assert_eq!(shown_period("2026-01-01", "2027-01-01"), "2026");
    assert_eq!(shown_period("2026-10-01", "2027-01-01"), "2026Q4");
    assert_eq!(shown_period("2026-12-01", "2027-01-01"), "2026-12");
    assert_eq!(shown_period("2026-02-02", "2026-02-09"), "2026-W06");
    assert_eq!(shown_period("2024-12-30", "2025-01-06"), "2025-W01");
    assert_eq!(shown_period("2026-12-31", "2027-01-01"), "2026-12-31");
    assert_eq!(
        shown_period("2026-12-29", "2027-01-05"),
        "2026-12-29..2027-01-04"
    );
    assert_eq!(
        shown_period("2026-01-01", "2026-07-01"),
        "2026-01-01..2026-06-30"
    );
}

#[test]
fn declared_accounts_join_the_section_of_their_type() {
    let books = format!("account liabilities:mortgage\naccount expenses:travel\n{BOOKS}");
    let declared = lines(&books, Command::BalanceSheet, &["--declared", "--empty"]);
    assert_eq!(
        declared[5..9],
        [
            "== Liabilities",
            "liabilities:mortgage: 0 ; 0 ; 0",
            "liabilities:card: $100 ; $100 ; $100",
            "liabilities:loan: $300 ; $300 ; $300",
        ]
    );
    assert!(!declared.iter().any(|line| line.contains("travel")));
}

#[test]
fn retained_earnings_keep_the_tags_their_postings_inherit() {
    assert_eq!(
        lines(BOOKS, Command::BalanceSheetEquity, &["tag:entity=work"]),
        [
            "# Balance Sheet With Equity 2026-03-01",
            "== Assets",
            "=: 0 ; 0 ; 0",
            "== Liabilities",
            "=: 0 ; 0 ; 0",
            "== Equity",
            "equity:retained earnings: $2000 ; $2000 ; $2000",
            "=: $2000 ; $2000 ; $2000",
            "Net: $-2000 ; $-2000 ; $-2000",
        ]
    );
}

#[test]
fn a_pivoted_posting_counts_in_the_section_of_its_own_account() {
    assert_eq!(
        lines(BOOKS, Command::BalanceSheet, &["--pivot=payee"]),
        [
            "# Balance Sheet 2026-03-01",
            "== Assets",
            "interest: $5 ; $5 ; $5",
            "loan: $300 ; $300 ; $300",
            "opening: $1500 ; $1500 ; $1500",
            "pay: $2000 ; $2000 ; $2000",
            "rent: $-900 ; $-900 ; $-900",
            "=: $2905 ; $2905 ; $2905",
            "== Liabilities",
            "card: $100 ; $100 ; $100",
            "loan: $300 ; $300 ; $300",
            "=: $400 ; $400 ; $400",
            "Net: $2505 ; $2505 ; $2505",
        ]
    );
}

#[test]
fn a_tree_folds_each_section_to_the_depth() {
    assert_eq!(
        lines(BOOKS, Command::BalanceSheet, &["--tree", "--depth=2"])[1..],
        [
            "== Assets",
            "assets:bank: $2905 ; $2905 ; $2905",
            "=: $2905 ; $2905 ; $2905",
            "== Liabilities",
            "liabilities: $400 ; $400 ; $400",
            "liabilities:card: $100 ; $100 ; $100",
            "liabilities:loan: $300 ; $300 ; $300",
            "=: $400 ; $400 ; $400",
            "Net: $2505 ; $2505 ; $2505",
        ]
    );
}

/// hledger adds the sections' unrounded averages: `$1 / 3` less `$2 / 3`,
/// each rounded to ten places first, would be one less in the last place.
#[test]
fn the_net_average_is_rounded_once() {
    let books = "\
2026-01-01 a
    assets:x         $1
    equity:y

2026-01-02 b
    equity:z         $2
    liabilities:l
";
    let words = [
        "--monthly",
        "--change",
        "--begin=2026-01-01",
        "--end=2026-04-01",
    ];
    assert_eq!(
        lines(books, Command::BalanceSheet, &words)[1..],
        [
            "== Assets",
            "assets:x: $1 | 0 | 0 ; $1 ; $0.3333333333",
            "=: $1 | 0 | 0 ; $1 ; $0.3333333333",
            "== Liabilities",
            "liabilities:l: $2 | 0 | 0 ; $2 ; $0.6666666667",
            "=: $2 | 0 | 0 ; $2 ; $0.6666666667",
            "Net: $-1 | 0 | 0 ; $-1 ; $-0.3333333333",
        ]
    );
}

#[test]
fn flags_hledger_refuses_for_these_commands_are_invalid() {
    let journal = crate::parse::parse_journal(BOOKS, "t.journal").expect("parse");
    for (flag, said) in [
        ("invert", "Unknown flag: --invert"),
        ("related", "Unknown flag: --related"),
        ("transpose", "Unknown flag: --transpose"),
    ] {
        let mut options =
            interpret(Command::BalanceSheet, &[], &[] as &[&str], TODAY).expect("options");
        match flag {
            "invert" => options.invert = true,
            "related" => options.related = true,
            _ => options.transpose = true,
        }
        assert_eq!(
            over(compound, &[&journal], &options),
            Err(CommandError::Invalid(said.to_string()))
        );
    }
}

/// A retained earnings copy has the tags of the posting it copies, and
/// never `equity`'s.
#[test]
fn retained_earnings_copies_keep_the_tags_of_what_they_copy() {
    let books = format!("account equity  ; entity: home\n{BOOKS}");
    assert_eq!(
        lines(&books, Command::BalanceSheetEquity, &["tag:entity=work"]),
        [
            "# Balance Sheet With Equity 2026-03-01",
            "== Assets",
            "=: 0 ; 0 ; 0",
            "== Liabilities",
            "=: 0 ; 0 ; 0",
            "== Equity",
            "equity:retained earnings: $2000 ; $2000 ; $2000",
            "=: $2000 ; $2000 ; $2000",
            "Net: $-2000 ; $-2000 ; $-2000",
        ]
    );
    assert_eq!(
        lines(&books, Command::BalanceSheetEquity, &["tag:entity=home"]),
        [
            "# Balance Sheet With Equity 2026-03-01",
            "== Assets",
            "=: 0 ; 0 ; 0",
            "== Liabilities",
            "liabilities:card: $100 ; $100 ; $100",
            "=: $100 ; $100 ; $100",
            "== Equity",
            "equity:opening: $1500 ; $1500 ; $1500",
            "=: $1500 ; $1500 ; $1500",
            "Net: $-1600 ; $-1600 ; $-1600",
        ]
    );
}

/// A lunch whose postings are tagged with names of other types.
const KINDS: &str = "\
2026-01-02 opening
    assets:bank       $1000
    equity:opening

2026-01-10 lunch
    expenses:food       $20  ; kind: assets:cash
    assets:bank              ; kind: expenses:meals
";

/// hledger copies retained earnings after it pivots: the bank leg pivoted
/// to an expense name is copied, the food leg pivoted to an asset name
/// isn't, and the copy keeps the retained earnings account.
#[test]
fn bse_pivoted_copies_by_the_pivoted_names_type() {
    assert_eq!(
        lines(KINDS, Command::BalanceSheetEquity, &["--pivot=kind"]),
        [
            "# Balance Sheet With Equity 2026-01-10",
            "== Assets",
            "-: $1000 ; $1000 ; $1000",
            "assets:cash: $20 ; $20 ; $20",
            "expenses:meals: $-20 ; $-20 ; $-20",
            "=: $1000 ; $1000 ; $1000",
            "== Liabilities",
            "=: 0 ; 0 ; 0",
            "== Equity",
            "-: $1000 ; $1000 ; $1000",
            "equity:retained earnings: $20 ; $20 ; $20",
            "=: $1020 ; $1020 ; $1020",
            "Net: $-20 ; $-20 ; $-20",
        ]
    );
}

/// Shares bought at a cost, then priced higher.
const PRICED: &str = "\
P 2026-03-31 ACME $12

2026-01-02 opening
    assets:checking  $1000
    equity:opening

2026-02-10 buy
    assets:broker  10 ACME @ $10
    assets:checking
";

#[test]
fn a_valued_bse_offsets_what_valuation_adds_with_unrealised_gains() {
    assert_eq!(
        lines(PRICED, Command::BalanceSheetEquity, &["--market"]),
        [
            "# Balance Sheet With Equity 2026-03-31, valued at period ends",
            "== Assets",
            "assets:broker: $120 ; $120 ; $120",
            "assets:checking: $900 ; $900 ; $900",
            "=: $1020 ; $1020 ; $1020",
            "== Liabilities",
            "=: 0 ; 0 ; 0",
            "== Equity",
            "equity:opening: $1000 ; $1000 ; $1000",
            "equity:unrealised gain: $20 ; $20 ; $20",
            "=: $1020 ; $1020 ; $1020",
            "Net: $0 ; $0 ; $0",
        ]
    );
}

#[test]
fn titles_say_what_valuechange_and_gain_compute() {
    let title = |command, words: &[&str]| lines(PRICED, command, words).remove(0);
    assert_eq!(
        title(Command::BalanceSheet, &["--gain"]),
        "# Balance Sheet 2026-03-31 (Historical Gain), valued at period ends"
    );
    assert_eq!(
        title(
            Command::BalanceSheet,
            &["--gain", "--cumulative", "--monthly"]
        ),
        "# Monthly Balance Sheet 2026Q1 (Cumulative Gain), valued at period ends"
    );
    // A change in value's own words say it is at period ends.
    assert_eq!(
        title(Command::IncomeStatement, &["--valuechange"]),
        "# Income Statement 2026-01-02..2026-03-31 (Period-End Value Changes)"
    );
    assert_eq!(
        title(Command::BalanceSheet, &["--valuechange", "--historical"]),
        "# Balance Sheet 2026-03-31 (Historical Ending Balances), valued at period ends"
    );
}
