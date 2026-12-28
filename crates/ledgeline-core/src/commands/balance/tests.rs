//! `balance` on small invented journals. Every expectation is hledger
//! 2.0.99's `-O json` answer to the same journal and arguments (checked
//! 2026-12-19), each row written as its indent, display name and amounts
//! (numbers without trailing zeros), the totals row last after `=`.

use super::*;
use crate::Dec;
use crate::commands::over;
use crate::report_options::{Command, FlagUse, flags, interpret};

const TODAY: &str = "2026-12-19";

/// `words`: long flags (`--tree`, `--depth=1`) and query terms.
fn run(text: &str, words: &[&str]) -> Result<Answer, CommandError> {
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
    let options = interpret(Command::Balance, &flags, &query, TODAY).expect("options");
    over(balance, &[&journal], &options)
}

fn rows(text: &str, words: &[&str]) -> Vec<String> {
    match run(text, words).unwrap_or_else(|e| panic!("{e}")) {
        Answer::Balance(report) => report
            .rows
            .iter()
            .map(|row| {
                let indent = "  ".repeat(row.indent as usize);
                format!("{indent}{} {}", row.display_name, amounts(&row.amounts))
            })
            .chain([format!("= {}", amounts(&report.total))])
            .collect(),
        Answer::PeriodicBalance(report) => report
            .rows
            .iter()
            .chain([&report.totals])
            .map(|row| {
                let cells: Vec<String> = row.amounts.iter().map(amounts).collect();
                format!(
                    "{}: {} ; {} ; {}",
                    row.name.as_deref().unwrap_or("="),
                    cells.join(" | "),
                    amounts(&row.total),
                    amounts(&row.average)
                )
            })
            .collect(),
        other => panic!("not a balance report: {other:?}"),
    }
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
account expenses:food
account assets:bank:checking  ; type: C
account income:salary

2026-01-03 pay
    assets:bank:checking   $1,000.00
    income:salary

2026-01-05 shop
    expenses:food:groceries   $40.00
    expenses:auto             $25.50
    assets:bank:checking

2026-02-01 move
    assets:bank:savings     $100.00
    assets:bank:checking

2026-02-10 refund
    expenses:auto            $-25.50
    assets:bank:checking      $25.50

2026-03-11 tiny
    expenses:misc     $0.001
    equity:rounding
";

#[test]
fn a_list_hides_accounts_that_add_up_to_zero_unless_empty_keeps_them() {
    assert_eq!(
        rows(BOOKS, &[]),
        [
            "assets:bank:checking $860",
            "assets:bank:savings $100",
            "equity:rounding $-0.001",
            "expenses:food:groceries $40",
            "expenses:misc $0.001",
            "income:salary $-1000",
            "= $0",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--empty"]),
        [
            "assets:bank:checking $860",
            "assets:bank:savings $100",
            "equity:rounding $-0.001",
            "expenses:food:groceries $40",
            "expenses:auto $0",
            "expenses:misc $0.001",
            "income:salary $-1000",
            "= $0",
        ]
    );
}

#[test]
fn a_tree_folds_a_parent_with_one_shown_child_into_its_line() {
    assert_eq!(
        rows(BOOKS, &["--tree"]),
        [
            "assets:bank $960",
            "  checking $860",
            "  savings $100",
            "equity:rounding $-0.001",
            "expenses $40.001",
            "  food:groceries $40",
            "  misc $0.001",
            "income:salary $-1000",
            "= $0",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--tree", "--empty"]),
        [
            "assets:bank $960",
            "  checking $860",
            "  savings $100",
            "equity:rounding $-0.001",
            "expenses $40.001",
            "  food:groceries $40",
            "  auto $0",
            "  misc $0.001",
            "income:salary $-1000",
            "= $0",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--depth=1"]),
        [
            "assets $960",
            "equity $-0.001",
            "expenses $40.001",
            "income $-1000",
            "= $0",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--tree", "--drop=1"]),
        [
            "bank $960",
            "  checking $860",
            "  savings $100",
            "rounding $-0.001",
            "food:groceries $40",
            "misc $0.001",
            "salary $-1000",
            "= $0",
        ]
    );
}

#[test]
fn columns_change_accumulate_or_carry_the_balance_before_the_start() {
    assert_eq!(
        rows(BOOKS, &["--monthly", "--tree"]),
        [
            "assets:bank: $934.5 | $25.5 | 0 ; $960 ; $320",
            "assets:bank:checking: $934.5 | $-74.5 | 0 ; $860 ; $286.6666666667",
            "assets:bank:savings: 0 | $100 | 0 ; $100 ; $33.3333333333",
            "equity:rounding: 0 | 0 | $-0.001 ; $-0.001 ; $-0.0003333333",
            "expenses: $65.5 | $-25.5 | $0.001 ; $40.001 ; $13.3336666667",
            "expenses:food:groceries: $40 | 0 | 0 ; $40 ; $13.3333333333",
            "expenses:auto: $25.5 | $-25.5 | 0 ; $0 ; $0",
            "expenses:misc: 0 | 0 | $0.001 ; $0.001 ; $0.0003333333",
            "income:salary: $-1000 | 0 | 0 ; $-1000 ; $-333.3333333333",
            "=: $0 | $0 | $0 ; $0 ; $0",
        ]
    );
    assert_eq!(
        rows(
            BOOKS,
            &["--monthly", "--historical", "--begin=2026-02-01", "assets"]
        ),
        [
            "assets:bank:checking: $860 | $860 ; $860 ; $860",
            "assets:bank:savings: $100 | $100 ; $100 ; $100",
            "=: $960 | $960 ; $960 ; $960",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--monthly", "--cumulative", "assets"]),
        [
            "assets:bank:checking: $934.5 | $860 | $860 ; $860 ; $884.8333333333",
            "assets:bank:savings: 0 | $100 | $100 ; $100 ; $66.6666666667",
            "=: $934.5 | $960 | $960 ; $960 ; $951.5",
        ]
    );
    // With no interval, -H is still the balance at the end.
    assert_eq!(
        rows(BOOKS, &["--historical", "--begin=2026-02-01", "assets"]),
        [
            "assets:bank:checking $860",
            "assets:bank:savings $100",
            "= $960",
        ]
    );
}

#[test]
fn sort_amount_orders_siblings_largest_first_after_invert() {
    assert_eq!(
        rows(BOOKS, &["--sort-amount"]),
        [
            "assets:bank:checking $860",
            "assets:bank:savings $100",
            "expenses:food:groceries $40",
            "expenses:misc $0.001",
            "equity:rounding $-0.001",
            "income:salary $-1000",
            "= $0",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--tree", "--sort-amount", "--invert"]),
        [
            "income:salary $1000",
            "equity:rounding $0.001",
            "expenses $-40.001",
            "  misc $-0.001",
            "  food:groceries $-40",
            "assets:bank $-960",
            "  savings $-100",
            "  checking $-860",
            "= $0",
        ]
    );
}

#[test]
fn averages_percentages_and_counts_round_at_ten_places() {
    assert_eq!(
        rows(BOOKS, &["--monthly", "--average", "expenses:food"]),
        [
            "expenses:food:groceries: $40 | 0 | 0 ; $40 ; $13.3333333333",
            "=: $40 | 0 | 0 ; $40 ; $13.3333333333",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--percent", "expenses"]),
        [
            "expenses:food:groceries %99.9975000625",
            "expenses:misc %0.0024999375",
            "= %100",
        ]
    );
    assert_eq!(
        rows(BOOKS, &["--monthly", "--count"]),
        [
            "assets:bank:checking: 2 | 2 | 0 ; 4 ; 1.3333333333",
            "assets:bank:savings: 0 | 1 | 0 ; 1 ; 0.3333333333",
            "equity:rounding: 0 | 0 | 1 ; 1 ; 0.3333333333",
            "expenses:food:groceries: 1 | 0 | 0 ; 1 ; 0.3333333333",
            "expenses:auto: 1 | 1 | 0 ; 2 ; 0.6666666667",
            "expenses:misc: 0 | 0 | 1 ; 1 ; 0.3333333333",
            "income:salary: 1 | 0 | 0 ; 1 ; 0.3333333333",
            "=: 5 | 4 | 2 ; 11 ; 3.6666666667",
        ]
    );
}

#[test]
fn declared_with_empty_adds_the_declared_accounts_the_query_accepts() {
    assert_eq!(
        rows(BOOKS, &["--declared", "--empty", "not:assets"]),
        [
            "equity:rounding $-0.001",
            "expenses:food 0",
            "expenses:food:groceries $40",
            "expenses:auto $0",
            "expenses:misc $0.001",
            "income:salary $-1000",
            "= $-960",
        ]
    );
    // `payee:` and `note:` are tag queries to hledger, which no account
    // passes; `desc:` isn't one.
    let paid = "account a\naccount b:c\n\n2026-01-05 shop | n\n    a  $1\n    d\n";
    for term in ["payee:shop", "note:n"] {
        assert_eq!(
            rows(paid, &["--declared", "--empty", term]),
            ["a $1", "d $-1", "= $0"],
            "{term}"
        );
    }
    assert_eq!(
        rows(paid, &["--declared", "--empty", "desc:shop"]),
        ["a $1", "b:c 0", "d $-1", "= $0"]
    );
    // Without -E it changes nothing.
    assert_eq!(
        rows(BOOKS, &["--declared", "income"]),
        ["income:salary $-1000", "= $-1000"]
    );
    let declared_only = "account assets:cash\naccount expenses:food\naccount expenses\n";
    assert_eq!(
        rows(declared_only, &["--declared", "--empty"]),
        ["expenses 0", "expenses:food 0", "assets:cash 0", "= 0"]
    );
    assert_eq!(
        rows(declared_only, &["--declared", "--empty", "--tree"]),
        ["expenses 0", "  food 0", "assets:cash 0", "= 0"]
    );
    // A journal with no dates still has one (dateless) column.
    assert_eq!(
        rows(declared_only, &["--monthly", "--declared", "--empty"]),
        [
            "expenses: 0 ; 0 ; 0",
            "expenses:food: 0 ; 0 ; 0",
            "assets:cash: 0 ; 0 ; 0",
            "=: 0 ; 0 ; 0",
        ]
    );
    let Ok(Answer::PeriodicBalance(report)) = run(declared_only, &["--monthly"]) else {
        panic!("a periodic report");
    };
    assert_eq!(report.dates, [json::Span::default()]);
}

/// Two amounts in one posting, a transaction tag, a posting tag.
const TAGGED: &str = "\
2026-01-01 * (A1) lunch  ; client: acme
    expenses:meals     $12.00
    expenses:fx        €5.00
    assets:cash       $-12.00
    assets:cash        €-5.00

2026-01-02 ! dinner
    expenses:meals     $30.00  ; client: beta
    assets:cash
";

#[test]
fn pivot_names_rows_by_a_field_and_empty_values_show_as_a_dash() {
    assert_eq!(
        rows(TAGGED, &["--pivot=client"]),
        ["- $-30", "beta $30", "= $0, €0"]
    );
    // An account term matches the pivoted name or the posting's own account.
    assert_eq!(rows(TAGGED, &["--pivot=client", "acme"]), ["= $0, €0"]);
    assert_eq!(
        rows(TAGGED, &["--pivot=client", "expenses:fx"]),
        ["acme €5", "= €5"]
    );
}

#[test]
fn cur_and_amt_keep_amounts_while_negated_ones_only_select_postings() {
    assert_eq!(
        rows(TAGGED, &["cur:€"]),
        ["assets:cash €-5", "expenses:fx €5", "= €0"]
    );
    assert_eq!(
        rows(TAGGED, &["not:cur:€"]),
        ["assets:cash $-42", "expenses:meals $42", "= $0"]
    );
    assert_eq!(
        rows(TAGGED, &["amt:>20"]),
        ["assets:cash $-30", "expenses:meals $30", "= $0"]
    );
    assert_eq!(
        rows(TAGGED, &["--cleared"]),
        [
            "assets:cash $-12, €-5",
            "expenses:fx €5",
            "expenses:meals $12",
            "= $0, €0",
        ]
    );
}

#[test]
fn a_row_looks_zero_at_the_precision_its_amounts_were_written_with() {
    // `commodity $1,000.00` shows two places, but `$0.001` was written with
    // three, so it isn't zero.
    let written = "\
commodity $1,000.00

2026-01-01 one
    expenses:tiny     $0.001
    expenses:food     $1.00
    assets:cash

2026-01-02 two
    expenses:small     €0.004
    expenses:big       €1.00
    assets:cash
";
    assert_eq!(
        rows(written, &[]),
        [
            "assets:cash $-1.001, €-1.004",
            "expenses:big €1",
            "expenses:food $1",
            "expenses:small €0.004",
            "expenses:tiny $0.001",
            "= $0, €0",
        ]
    );
    // An auto posting's multiplied amount keeps the two places of the
    // amount it multiplies, so these look zero (and only -E shows them).
    let multiplied = "\
= expenses:x
    (budget:x)    *0.0001
    (budget:y)    *0.001

2026-01-01 one
    expenses:x     $1.00
    assets:cash
";
    assert_eq!(
        rows(multiplied, &["--auto"]),
        ["assets:cash $-1", "expenses:x $1", "= $0.0011"]
    );
    assert_eq!(
        rows(multiplied, &["--auto", "--empty"]),
        [
            "assets:cash $-1",
            "budget:x $0.0001",
            "budget:y $0.001",
            "expenses:x $1",
            "= $0.0011",
        ]
    );
}

#[test]
fn amounts_carry_the_journals_commodity_styles() {
    // A declared style, else the first written amount's with the most
    // places any written amount uses.
    let text = "\
commodity $1,000.00

2026-01-01 one
    expenses:tiny     $0.001
    expenses:food     $1.00
    assets:cash

2026-01-02 two
    expenses:big       €1.00
    expenses:small     €0.004
    assets:cash
";
    let Ok(Answer::Balance(report)) = run(text, &[]) else {
        panic!("a balance report");
    };
    // Each row as its name, then each commodity with its places.
    let precisions: Vec<String> = report
        .rows
        .iter()
        .map(|row| {
            let styles: Vec<String> = row
                .amounts
                .iter()
                .map(|amount| {
                    let places = amount.style.as_ref().map(|style| style.precision);
                    format!("{}{places:?}", amount.commodity)
                })
                .collect();
            format!("{} {}", row.name, styles.join(" "))
        })
        .collect();
    assert_eq!(
        precisions,
        [
            "assets:cash $Some(2) €Some(3)",
            "expenses:big €Some(3)",
            "expenses:food $Some(2)",
            "expenses:small €Some(3)",
            "expenses:tiny $Some(2)",
        ]
    );
}

/// The account rule: a declared subtype doesn't stop the names of other
/// accounts implying it. hledger stops guessing Cash once some account
/// declares it, so it reads `assets:bank:savings` as a plain asset here;
/// declaring the base type, or the account's own, makes the two agree.
#[test]
fn a_declared_subtype_is_still_guessed_from_other_names() {
    let one_declared = "\
account assets:bank:checking  ; type: C

2026-01-01 one
    assets:bank:checking    $10
    assets:bank:savings     $5
    income:pay

2026-01-02 two
    assets:bank:savings     $3
    income:pay
";
    let cash = [
        "assets:bank:checking $10",
        "assets:bank:savings $8",
        "= $18",
    ];
    assert_eq!(rows(one_declared, &["type:C"]), cash);
    assert_eq!(rows(one_declared, &["type:A"]), cash);
    // The base type declared above it: savings inherits Asset, as in hledger.
    let base_declared = format!("account assets  ; type: A\n{one_declared}");
    assert_eq!(
        rows(&base_declared, &["type:C"]),
        ["assets:bank:checking $10", "= $10"]
    );
}

/// Food bought twice from the bank, once with the food posting dated a
/// month after its entry.
const RELATED: &str = "\
2026-01-05 shop
  expenses:food  $10
  assets:bank
2026-01-20 pay
  assets:bank  $50
  income:job
2026-02-10 dated
  expenses:food  $20  ; date: 2026-03-02
  assets:bank
";

/// `--related` adds up the postings the query doesn't match, in each entry
/// where it matches one; the report's dates are part of the match.
#[test]
fn related_adds_up_the_other_postings_of_the_matched_entries() {
    assert_eq!(
        rows(RELATED, &["--related", "food"]),
        ["assets:bank $-30", "= $-30"]
    );
    // The bank leg dated before the start is related but outside the
    // report, so a change report shows nothing, even with -E; -H counts it.
    assert_eq!(
        rows(RELATED, &["--related", "--begin=2026-03-01", "food"]),
        ["= 0"]
    );
    assert_eq!(
        rows(
            RELATED,
            &["--related", "--begin=2026-03-01", "--empty", "food"]
        ),
        ["= 0"]
    );
    assert_eq!(
        rows(
            RELATED,
            &["--related", "--historical", "--begin=2026-03-01", "food"]
        ),
        ["assets:bank $-30", "= $-30"]
    );
    // A related posting dated after the end falls in the last column.
    assert_eq!(
        rows(RELATED, &["--related", "--end=2026-03-01", "bank"]),
        ["expenses:food $30", "income:job $-50", "= $-20"]
    );
    assert_eq!(
        rows(
            RELATED,
            &["--related", "--monthly", "--end=2026-03-01", "bank"]
        ),
        [
            "expenses:food: $10 | $20 ; $30 ; $15",
            "income:job: $-50 | 0 ; $-50 ; $-25",
            "=: $-40 | $20 ; $-20 ; $-10",
        ]
    );
}

#[test]
fn what_balance_does_not_compute_yet_is_refused_by_name() {
    let error = run(RELATED, &["--budget", "--related"]).expect_err("refused");
    assert_eq!(
        error.unsupported(),
        Some("balance --budget with --related (-r)")
    );
}

/// Without `--date2` a `date2:` term is dropped; with it, it narrows the
/// period, read by secondary dates.
#[test]
fn a_date2_term_narrows_the_period_only_with_date2() {
    use crate::commands::register::tests::SECONDARY;
    assert_eq!(
        rows(SECONDARY, &["date2:2026-02", "expenses"]),
        ["expenses:a $15", "= $15"]
    );
    assert_eq!(
        rows(SECONDARY, &["--date2", "date2:2026-02", "expenses"]),
        ["expenses:a $9", "= $9"]
    );
}

/// Shares priced each month end, bought in two lots and mostly sold from
/// both.
const LOTS: &str = "\
P 2026-01-31 ACME $11
P 2026-02-28 ACME $13
P 2026-03-31 ACME $12

2026-01-10 buy
    assets:broker  10 ACME {$10}
    assets:checking

2026-02-10 buy more
    assets:broker  2 ACME {{$25}}
    assets:checking

2026-03-15 sell from both lots
    assets:broker  -11 ACME {} @ $14
    assets:checking  $154
    revenue:gains
";

#[test]
fn valuechange_starts_from_the_balance_before_the_report_valued_the_day_before() {
    // February: 12 ACME at $13 less 10 ACME at January's $11.
    assert_eq!(
        rows(
            LOTS,
            &[
                "--valuechange",
                "--monthly",
                "--begin=2026-02-01",
                "assets:broker"
            ]
        ),
        [
            "assets:broker: $46 | $-144 ; $-98 ; $-49",
            "=: $46 | $-144 ; $-98 ; $-49",
        ]
    );
}

#[test]
fn gain_counts_a_sale_from_several_lots_at_their_basis() {
    // The share left, from the second lot ($12.50), at $12; at the sale's
    // @ price instead of its lots' basis it would be $41.
    assert_eq!(
        rows(LOTS, &["--gain", "assets:broker"]),
        ["assets:broker $-0.5", "= $-0.5"]
    );
}

/// An account a `balance:` term matches by postings before the report shows
/// with no change, except with `--cumulative`, whose balances start at zero.
#[test]
fn a_balance_term_shows_dormant_accounts_except_with_cumulative() {
    let text = "2026-01-05 a\n    x  $100\n    y\n\n2026-03-05 b\n    z  $10\n    y\n";
    let words = |flag: &'static str| {
        ["--begin=2026-02", flag, "balance:>50"]
            .into_iter()
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(text, &words("")), ["x 0", "y $-10", "= $-10"]);
    assert_eq!(
        rows(text, &words("--historical")),
        ["x $100", "y $-110", "= $-10"]
    );
    assert_eq!(rows(text, &words("--cumulative")), ["y $-10", "= $-10"]);
}
