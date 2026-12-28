//! `balance --budget` on small invented journals. Every expectation is
//! hledger 2.0.99's `-O json` answer to the same journal and arguments
//! (checked 2026-12-20), written one line per row:
//!
//! `NAME: ACTUAL / GOAL | … T=ACTUAL / GOAL A=ACTUAL / GOAL`
//!
//! with the report's dates first and the totals row last. An amount is its
//! commodity, its number (no trailing zeros) and `p` and its style's
//! precision; `[]` is a zero with no commodity and `null` no goal.

use super::super::super::Answer;
use super::super::balance;
use crate::Dec;
use crate::commands::CommandError;
use crate::commands::over;
use crate::hledger::json;
use crate::report_options::{Command, FlagUse, flags, interpret};

const TODAY: &str = "2026-12-20";

/// `words`: long flags (`--monthly`, `--depth=1`) and query terms;
/// `--budget` is added unless one is given.
fn run(text: &str, words: &[&str]) -> Result<Answer, CommandError> {
    run_files(&[text], words)
}

fn run_files(texts: &[&str], words: &[&str]) -> Result<Answer, CommandError> {
    let journals: Vec<_> = texts
        .iter()
        .enumerate()
        .map(|(k, text)| {
            crate::parse::parse_journal(text, &format!("{k}.journal"))
                .unwrap_or_else(|e| panic!("{e}"))
        })
        .collect();
    let (mut flag_words, query): (Vec<&str>, Vec<&str>) =
        words.iter().partition(|word| word.starts_with("--"));
    if !flag_words.iter().any(|word| word.starts_with("--budget")) {
        flag_words.insert(0, "--budget");
    }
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
    let files: Vec<_> = journals.iter().collect();
    over(balance, &files, &options)
}

fn report(text: &str, words: &[&str]) -> Vec<String> {
    lines(run(text, words).unwrap_or_else(|e| panic!("{e}")))
}

fn lines(answer: Answer) -> Vec<String> {
    let Answer::Budget(report) = answer else {
        panic!("not a budget report: {answer:?}");
    };
    let dates: Vec<String> = report
        .dates
        .iter()
        .map(|span| span.start.clone().unwrap_or_else(|| "open".to_string()))
        .collect();
    std::iter::once(format!("dates: {}", dates.join(" ")))
        .chain(
            report
                .rows
                .iter()
                .map(|row| line(row.name.as_deref().unwrap_or("?"), row)),
        )
        .chain(std::iter::once(line("TOTAL", &report.totals)))
        .collect()
}

fn line(name: &str, row: &json::PeriodicRow<json::BudgetCell>) -> String {
    let cells: Vec<String> = row.amounts.iter().map(cell).collect();
    format!(
        "{name}: {}  T={}  A={}",
        cells.join(" | "),
        cell(&row.total),
        cell(&row.average)
    )
}

fn cell(cell: &json::BudgetCell) -> String {
    format!(
        "{} / {}",
        amounts(cell.actual.as_ref()),
        amounts(cell.budget.as_ref())
    )
}

fn amounts(amounts: Option<&json::MixedAmount>) -> String {
    match amounts {
        None => "null".to_string(),
        Some(amounts) if amounts.is_empty() => "[]".to_string(),
        Some(amounts) => amounts
            .iter()
            .map(|amount| {
                let precision = amount
                    .style
                    .as_ref()
                    .map_or_else(|| "?".to_string(), |style| style.precision.to_string());
                format!(
                    "{}{}p{precision}",
                    amount.commodity,
                    number(amount.quantity)
                )
            })
            .collect::<Vec<_>>()
            .join("+"),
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

fn refusal(text: &str, words: &[&str]) -> String {
    match run(text, words) {
        Err(CommandError::Unsupported(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// A monthly food goal, spending under it, beside it and outside any goal.
const SPENDING: &str = "\
~ monthly from 2026-01
    expenses:food     $400
    assets:bank

2026-01-05 shop
    expenses:food:groceries   $120.50
    assets:bank

2026-01-10 fun
    expenses:fun   $30
    assets:bank

2026-02-03 rent
    expenses:rent   $1000
    liabilities:card
";

#[test]
fn unbudgeted_accounts_move_to_their_budgeted_parent_or_to_unbudgeted() {
    assert_eq!(
        report(SPENDING, &["--monthly"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "<unbudgeted>: [] / null | $-1000p2 / null  T=$-1000p2 / []  A=$-500p2 / []",
            "assets:bank: $-150.5p2 / $-400p2 | [] / $-400p2  T=$-150.5p2 / $-800p2  A=$-75.25p2 / $-400p2",
            "expenses: $150.5p2 / $400p2 | $1000p2 / $400p2  T=$1150.5p2 / $800p2  A=$575.25p2 / $400p2",
            "expenses:food: $120.5p2 / $400p2 | [] / $400p2  T=$120.5p2 / $800p2  A=$60.25p2 / $400p2",
            "TOTAL: $0p2 / $0p2 | $0p2 / $0p2  T=$0p2 / $0p2  A=$0p2 / $0p2",
        ]
    );
}

#[test]
fn empty_keeps_unbudgeted_names_under_unbudgeted_and_subaccounts_apart() {
    let expected = [
        "dates: 2026-01-01 2026-02-01",
        "<unbudgeted>:liabilities:card: [] / null | $-1000p2 / null  T=$-1000p2 / []  A=$-500p2 / []",
        "assets:bank: $-150.5p2 / $-400p2 | [] / $-400p2  T=$-150.5p2 / $-800p2  A=$-75.25p2 / $-400p2",
        "expenses:food: $120.5p2 / $400p2 | [] / $400p2  T=$120.5p2 / $800p2  A=$60.25p2 / $400p2",
        "expenses:food:groceries: $120.5p2 / null | [] / null  T=$120.5p2 / []  A=$60.25p2 / []",
        "expenses:fun: $30p2 / null | [] / null  T=$30p2 / []  A=$15p2 / []",
        "expenses:rent: [] / null | $1000p2 / null  T=$1000p2 / []  A=$500p2 / []",
        "TOTAL: $0p2 / $0p2 | $0p2 / $0p2  T=$0p2 / $0p2  A=$0p2 / $0p2",
    ];
    assert_eq!(report(SPENDING, &["--monthly", "--empty"]), expected);
    // `-%` changes nothing in a budget report.
    assert_eq!(
        report(SPENDING, &["--monthly", "--empty", "--percent"]),
        expected
    );
}

#[test]
fn with_no_interval_each_side_keeps_its_own_period() {
    // The goals run from the 1st, the actual changes from the first
    // transaction: two cells under one date span, as hledger writes them.
    assert_eq!(
        report(SPENDING, &[]),
        [
            "dates: 2026-01-05",
            "<unbudgeted>: $-1000p2 / null  T=$-1000p2 / []  A=$-1000p2 / []",
            "assets:bank: [] / $-400p2 | $-150.5p2 / null  T=$-150.5p2 / $-400p2  A=$-75.25p2 / $-400p2",
            "expenses: [] / $400p2 | $1150.5p2 / null  T=$1150.5p2 / $400p2  A=$575.25p2 / $400p2",
            "expenses:food: [] / $400p2 | $120.5p2 / null  T=$120.5p2 / $400p2  A=$60.25p2 / $400p2",
            "TOTAL: [] / $0p2 | $0p2 / null  T=$0p2 / $0p2  A=$0p2 / $0p2",
        ]
    );
}

#[test]
fn sort_amount_orders_the_tree_by_actual_change() {
    assert_eq!(
        report(SPENDING, &["--monthly", "--sort-amount"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "expenses: $150.5p2 / $400p2 | $1000p2 / $400p2  T=$1150.5p2 / $800p2  A=$575.25p2 / $400p2",
            "expenses:food: $120.5p2 / $400p2 | [] / $400p2  T=$120.5p2 / $800p2  A=$60.25p2 / $400p2",
            "assets:bank: $-150.5p2 / $-400p2 | [] / $-400p2  T=$-150.5p2 / $-800p2  A=$-75.25p2 / $-400p2",
            "<unbudgeted>: [] / null | $-1000p2 / null  T=$-1000p2 / []  A=$-500p2 / []",
            "TOTAL: $0p2 / $0p2 | $0p2 / $0p2  T=$0p2 / $0p2  A=$0p2 / $0p2",
        ]
    );
}

#[test]
fn invert_and_depth_apply_to_goals_too() {
    assert_eq!(
        report(SPENDING, &["--monthly", "--invert", "--depth=1"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "<unbudgeted>: [] / null | $1000p2 / null  T=$1000p2 / []  A=$500p2 / []",
            "assets: $150.5p2 / $400p2 | [] / $400p2  T=$150.5p2 / $800p2  A=$75.25p2 / $400p2",
            "expenses: $-150.5p2 / $-400p2 | $-1000p2 / $-400p2  T=$-1150.5p2 / $-800p2  A=$-575.25p2 / $-400p2",
            "TOTAL: $0p2 / $0p2 | $0p2 / $0p2  T=$0p2 / $0p2  A=$0p2 / $0p2",
        ]
    );
    assert_eq!(
        report(SPENDING, &["--monthly", "--empty", "--depth=2"])[1],
        "<unbudgeted>:liabilities: [] / null | $-1000p2 / null  T=$-1000p2 / []  A=$-500p2 / []"
    );
    assert_eq!(
        report(SPENDING, &["--monthly", "--depth=0"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "...: $0p2 / $0p2 | $0p2 / $0p2  T=$0p2 / $0p2  A=$0p2 / $0p2",
            "TOTAL: $0p2 / $0p2 | $0p2 / $0p2  T=$0p2 / $0p2  A=$0p2 / $0p2",
        ]
    );
}

#[test]
fn statuses_and_descriptions_select_actual_postings_only() {
    let goals_alone = [
        "dates: 2026-01-01 2026-02-01",
        "assets:bank: [] / $-400p2 | [] / $-400p2  T=[] / $-800p2  A=[] / $-400p2",
        "expenses:food: [] / $400p2 | [] / $400p2  T=[] / $800p2  A=[] / $400p2",
        "TOTAL: [] / $0p2 | [] / $0p2  T=[] / $0p2  A=[] / $0p2",
    ];
    assert_eq!(report(SPENDING, &["--monthly", "--cleared"]), goals_alone);
    assert_eq!(
        report(SPENDING, &["--monthly", "desc:nothing"]),
        goals_alone
    );
}

#[test]
fn an_account_term_matches_an_actual_posting_by_either_name() {
    // `fun` is `expenses:fun` reported as `expenses`; `liabilities` is
    // `liabilities:card` reported as `<unbudgeted>`.
    assert_eq!(
        report(SPENDING, &["--monthly", "fun", "liabilities"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "<unbudgeted>: [] / null | $-1000p2 / null  T=$-1000p2 / []  A=$-500p2 / []",
            "expenses: $30p2 / null | [] / null  T=$30p2 / []  A=$15p2 / []",
            // No goal posting is selected, so no cell has a goal.
            "TOTAL: $30p2 / null | $-1000p2 / null  T=$-970p2 / []  A=$-485p2 / []",
        ]
    );
    assert_eq!(
        report(SPENDING, &["--monthly", "type:x"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "expenses: $150.5p2 / $400p2 | $1000p2 / $400p2  T=$1150.5p2 / $800p2  A=$575.25p2 / $400p2",
            "expenses:food: $120.5p2 / $400p2 | [] / $400p2  T=$120.5p2 / $800p2  A=$60.25p2 / $400p2",
            "TOTAL: $150.5p2 / $400p2 | $1000p2 / $400p2  T=$1150.5p2 / $800p2  A=$575.25p2 / $400p2",
        ]
    );
}

/// Two goals under one parent, met in one month.
const TWO_GOALS: &str = "\
~ monthly
    expenses:food   $100
    expenses:rent   $500
    assets:bank

2026-03-02 shop
    expenses:food   $80
    expenses:rent   $500
    assets:bank
";

#[test]
fn a_tree_shows_a_parent_of_two_goals_that_a_list_leaves_out() {
    assert_eq!(
        report(TWO_GOALS, &["--monthly"]),
        [
            "dates: 2026-03-01",
            "assets:bank: $-580p0 / $-600p0  T=$-580p0 / $-600p0  A=$-580p0 / $-600p0",
            "expenses:food: $80p0 / $100p0  T=$80p0 / $100p0  A=$80p0 / $100p0",
            "expenses:rent: $500p0 / $500p0  T=$500p0 / $500p0  A=$500p0 / $500p0",
            "TOTAL: $0p0 / $0p0  T=$0p0 / $0p0  A=$0p0 / $0p0",
        ]
    );
    assert_eq!(
        report(TWO_GOALS, &["--monthly", "--tree"]),
        [
            "dates: 2026-03-01",
            "assets:bank: $-580p0 / $-600p0  T=$-580p0 / $-600p0  A=$-580p0 / $-600p0",
            "expenses: $580p0 / $600p0  T=$580p0 / $600p0  A=$580p0 / $600p0",
            "expenses:food: $80p0 / $100p0  T=$80p0 / $100p0  A=$80p0 / $100p0",
            "expenses:rent: $500p0 / $500p0  T=$500p0 / $500p0  A=$500p0 / $500p0",
            "TOTAL: $0p0 / $0p0  T=$0p0 / $0p0  A=$0p0 / $0p0",
        ]
    );
}

const DESCRIBED: &str = "\
~ monthly  Food budget
    expenses:food   $100
    assets:bank

~ monthly  rent budget
    expenses:rent   $500
    assets:bank

2026-03-02 shop
    expenses:food   $80
    expenses:rent:flat   $500
    assets:bank
";

#[test]
fn a_budget_pattern_picks_the_goals_but_every_rule_budgets_its_accounts() {
    assert_eq!(
        report(DESCRIBED, &["--monthly", "--budget=FOOD"]),
        [
            "dates: 2026-03-01",
            "assets:bank: $-580p0 / $-100p0  T=$-580p0 / $-100p0  A=$-580p0 / $-100p0",
            "expenses:food: $80p0 / $100p0  T=$80p0 / $100p0  A=$80p0 / $100p0",
            "expenses:rent: $500p0 / null  T=$500p0 / []  A=$500p0 / []",
            "TOTAL: $0p0 / $0p0  T=$0p0 / $0p0  A=$0p0 / $0p0",
        ]
    );
    assert_eq!(
        report(DESCRIBED, &["--monthly", "--budget=rent", "--empty"]),
        [
            "dates: 2026-03-01",
            "assets:bank: $-580p0 / $-500p0  T=$-580p0 / $-500p0  A=$-580p0 / $-500p0",
            "expenses:food: $80p0 / null  T=$80p0 / []  A=$80p0 / []",
            "expenses:rent: $500p0 / $500p0  T=$500p0 / $500p0  A=$500p0 / $500p0",
            "expenses:rent:flat: $500p0 / null  T=$500p0 / []  A=$500p0 / []",
            "TOTAL: $0p0 / $0p0  T=$0p0 / $0p0  A=$0p0 / $0p0",
        ]
    );
}

/// A yearly goal set in January, in a commodity only the rule uses, and
/// actual spending from March.
const YEARLY: &str = "\
account expenses:rent
account assets:bank
account expenses:unused

~ yearly from 2026
    expenses:rent     €12000.000
    assets:bank

2026-03-05 rent
    expenses:rent   $1000
    assets:bank

2026-04-03 rent
    expenses:rent   $1000
    assets:bank
";

#[test]
fn periods_with_a_gap_between_them_make_one_undated_column() {
    // The January goal period and the March and April actual ones don't
    // meet; the goal falls before the report, so no rule budgets anything.
    assert_eq!(
        report(YEARLY, &["--monthly"]),
        [
            "dates: open",
            "TOTAL: $0p0 / null | $0p0 / null  T=$0p0 / []  A=$0p0 / []",
        ]
    );
    assert_eq!(
        report(YEARLY, &["--monthly", "--declared", "--empty"]),
        [
            "dates: open",
            "<unbudgeted>:assets:bank: $-1000p0 / null | $-1000p0 / null  T=$-2000p0 / []  A=$-1000p0 / []",
            "<unbudgeted>:expenses:rent: $1000p0 / null | $1000p0 / null  T=$2000p0 / []  A=$1000p0 / []",
            "assets:bank: [] / null | [] / null  T=[] / []  A=[] / []",
            "expenses:rent: [] / null | [] / null  T=[] / []  A=[] / []",
            "expenses:unused: [] / null | [] / null  T=[] / []  A=[] / []",
            "TOTAL: $0p0 / null | $0p0 / null  T=$0p0 / []  A=$0p0 / []",
        ]
    );
}

#[test]
fn historical_reads_goals_from_before_the_report() {
    assert_eq!(
        report(YEARLY, &["--monthly", "--historical"]),
        [
            "dates: open",
            "assets:bank: [] / €-12000p3  T=[] / €-12000p3  A=[] / €-12000p3",
            "expenses:rent: [] / €12000p3  T=[] / €12000p3  A=[] / €12000p3",
            "TOTAL: [] / €0p3 | $0p0 / null | $0p0 / null  T=$0p0 / null  A=$0p0 / €0p3",
        ]
    );
    assert_eq!(
        report(YEARLY, &["--monthly", "--cumulative"]),
        [
            "dates: open",
            "TOTAL: $0p0 / null | $0p0 / null  T=$0p0 / null  A=$0p0 / []",
        ]
    );
    assert_eq!(
        report(YEARLY, &["--quarterly", "--historical", "--begin=2026-04"]),
        [
            "dates: 2026-04-01",
            "assets:bank: [] / €-12000p3  T=[] / €-12000p3  A=[] / €-12000p3",
            "expenses:rent: [] / €12000p3  T=[] / €12000p3  A=[] / €12000p3",
            "TOTAL: $0p0 / €0p3  T=$0p0 / €0p3  A=$0p0 / €0p3",
        ]
    );
}

/// Goals in commodities only the rules use, beside a journal commodity.
const RULE_COMMODITIES: &str = "\
~ monthly
    (expenses:food)     5 ZZZ
    (expenses:fun)      2.50 ZZZ
    (expenses:gym)      1,000.5 YYY
    (expenses:pet)      3 YYY

2026-03-05 rent
    (expenses:rent)   1000 EUR
";

#[test]
fn a_commodity_only_the_rules_use_keeps_each_amounts_places() {
    assert_eq!(
        report(RULE_COMMODITIES, &["--monthly"]),
        [
            "dates: 2026-03-01",
            "expenses: EUR1000p0 / YYY1003.5p1+ZZZ7.5p2  T=EUR1000p0 / YYY1003.5p1+ZZZ7.5p2  \
             A=EUR1000p0 / YYY1003.5p1+ZZZ7.5p2",
            "expenses:food: [] / ZZZ5p0  T=[] / ZZZ5p0  A=[] / ZZZ5p0",
            "expenses:fun: [] / ZZZ2.5p2  T=[] / ZZZ2.5p2  A=[] / ZZZ2.5p2",
            "expenses:gym: [] / YYY1000.5p1  T=[] / YYY1000.5p1  A=[] / YYY1000.5p1",
            "expenses:pet: [] / YYY3p0  T=[] / YYY3p0  A=[] / YYY3p0",
            "TOTAL: EUR1000p0 / YYY1003.5p1+ZZZ7.5p2  T=EUR1000p0 / YYY1003.5p1+ZZZ7.5p2  \
             A=EUR1000p0 / YYY1003.5p1+ZZZ7.5p2",
        ]
    );
    assert_eq!(
        report(
            RULE_COMMODITIES,
            &["--monthly", "--begin=2026-03", "--end=2026-05", "--empty"]
        ),
        [
            "dates: 2026-03-01 2026-04-01",
            "expenses:food: [] / ZZZ5p0 | [] / ZZZ5p0  T=[] / ZZZ10p0  A=[] / ZZZ5p0",
            "expenses:fun: [] / ZZZ2.5p2 | [] / ZZZ2.5p2  T=[] / ZZZ5p2  A=[] / ZZZ2.5p2",
            "expenses:gym: [] / YYY1000.5p1 | [] / YYY1000.5p1  T=[] / YYY2001p1  \
             A=[] / YYY1000.5p1",
            "expenses:pet: [] / YYY3p0 | [] / YYY3p0  T=[] / YYY6p0  A=[] / YYY3p0",
            "expenses:rent: EUR1000p0 / null | [] / null  T=EUR1000p0 / []  A=EUR500p0 / []",
            "TOTAL: EUR1000p0 / YYY1003.5p1+ZZZ7.5p2 | [] / YYY1003.5p1+ZZZ7.5p2  \
             T=EUR1000p0 / YYY2007p1+ZZZ15p2  A=EUR500p0 / YYY1003.5p1+ZZZ7.5p2",
        ]
    );
}

#[test]
fn a_commodity_only_the_rules_use_takes_the_rules_style() {
    let Answer::Budget(report) = run(RULE_COMMODITIES, &["--monthly"]).expect("a report") else {
        panic!("not a budget report");
    };
    let goals = report.totals.amounts[0].budget.as_ref().expect("goals");
    let shown: Vec<_> = goals
        .iter()
        .map(|goal| {
            let style = goal.style.as_ref().expect("a style");
            (
                goal.commodity.as_str(),
                style.side,
                style.spaced,
                style.decimal_mark,
                style
                    .digit_groups
                    .as_ref()
                    .map(|groups| (groups.mark, groups.sizes.clone())),
            )
        })
        .collect();
    let right = crate::model::CommoditySide::Right;
    assert_eq!(
        shown,
        [
            ("YYY", right, true, Some('.'), Some((',', vec![3]))),
            ("ZZZ", right, true, Some('.'), None),
        ]
    );
}

/// A weekly goal on Tuesdays.
const TUESDAYS: &str = "\
~ every tuesday
    (expenses:coffee)   $5

2026-03-04 coffee
    (expenses:coffee)   $4

2026-03-19 coffee
    (expenses:coffee)   $4
";

#[test]
fn a_weekday_goal_starts_on_the_weekday_before_the_journal() {
    assert_eq!(
        report(TUESDAYS, &["--weekly"]),
        [
            "dates: 2026-02-23 2026-03-02 2026-03-09 2026-03-16",
            "expenses:coffee: [] / [] | $4p0 / $5p0 | [] / $5p0 | $4p0 / $5p0  T=$8p0 / $15p0  A=$2p0 / $3.75p0",
            "TOTAL: [] / [] | $4p0 / $5p0 | [] / $5p0 | $4p0 / $5p0  T=$8p0 / $15p0  A=$2p0 / $3.75p0",
        ]
    );
    assert_eq!(
        report(TUESDAYS, &[]),
        [
            "dates: 2026-03-04",
            "expenses:coffee: [] / $10p0 | $8p0 / null  T=$8p0 / $10p0  A=$4p0 / $10p0",
            "TOTAL: [] / $10p0 | $8p0 / null  T=$8p0 / $10p0  A=$4p0 / $10p0",
        ]
    );
    assert_eq!(
        report(TUESDAYS, &["--monthly"]),
        [
            "dates: 2026-02-01 2026-03-01",
            "expenses:coffee: [] / [] | $8p0 / $25p0  T=$8p0 / $25p0  A=$4p0 / $12.5p0",
            "TOTAL: [] / [] | $8p0 / $25p0  T=$8p0 / $25p0  A=$4p0 / $12.5p0",
        ]
    );
}

/// A `balance:` term reads each account's actual balance from the start, but
/// not the goals: those stay the report's own, unless `-H` shows them all.
#[test]
fn a_balance_term_adds_no_goals_from_before_the_report() {
    for interval in ["--weekly", "--monthly"] {
        assert_eq!(
            report(TUESDAYS, &[interval, "balance:>0"]),
            report(TUESDAYS, &[interval]),
            "{interval}"
        );
    }
    assert_eq!(
        report(TUESDAYS, &["balance:>0"]),
        report(TUESDAYS, &[]),
        "no interval"
    );
}

#[test]
fn a_day_of_the_year_goal_outranks_a_day_of_the_month_one() {
    let text = "\
~ every 15th day of month
    (expenses:gym)   $30

~ every 3/20
    (expenses:tax)   $200

2026-02-10 gym
    (expenses:gym)   $30

2026-03-25 tax
    (expenses:tax)   $180
";
    assert_eq!(
        report(text, &["--monthly"]),
        [
            "dates: 2026-02-01 2026-03-01",
            "expenses:gym: $30p0 / $30p0 | [] / $30p0  T=$30p0 / $60p0  A=$15p0 / $30p0",
            "expenses:tax: [] / [] | $180p0 / $200p0  T=$180p0 / $200p0  A=$90p0 / $100p0",
            "TOTAL: $30p0 / $30p0 | $180p0 / $230p0  T=$210p0 / $260p0  A=$105p0 / $130p0",
        ]
    );
    assert_eq!(
        report(text, &[]),
        [
            "dates: 2026-02-10",
            "expenses:gym: $30p0 / null | [] / $60p0  T=$30p0 / $60p0  A=$15p0 / $60p0",
            "expenses:tax: $180p0 / null | [] / $200p0  T=$180p0 / $200p0  A=$90p0 / $200p0",
            "TOTAL: $210p0 / null | [] / $260p0  T=$210p0 / $260p0  A=$105p0 / $260p0",
        ]
    );
}

#[test]
fn a_balance_assignment_goal_counts_from_the_goal_start() {
    let text = "\
~ monthly from 2026-01
    assets:savings   = $1000
    assets:bank

2026-01-10 save
    assets:savings  $200
    assets:bank
";
    assert_eq!(
        report(text, &["--monthly"]),
        [
            "dates: 2026-01-01",
            "assets:bank: $-200p0 / $-1000p0  T=$-200p0 / $-1000p0  A=$-200p0 / $-1000p0",
            "assets:savings: $200p0 / $1000p0  T=$200p0 / $1000p0  A=$200p0 / $1000p0",
            "TOTAL: $0p0 / $0p0  T=$0p0 / $0p0  A=$0p0 / $0p0",
        ]
    );
    // February's goal is what's left after January's: nothing.
    assert_eq!(
        report(text, &["--monthly", "--begin=2026-02"]),
        ["dates: 2026-02-01", "TOTAL: [] / []  T=[] / []  A=[] / []"]
    );
}

#[test]
fn declared_accounts_join_both_sides() {
    let text = format!("account expenses:unused\naccount assets:bank\n{SPENDING}");
    assert_eq!(
        report(&text, &["--monthly", "--declared", "--empty"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "<unbudgeted>:liabilities:card: [] / null | $-1000p2 / null  T=$-1000p2 / []  A=$-500p2 / []",
            "assets:bank: $-150.5p2 / $-400p2 | [] / $-400p2  T=$-150.5p2 / $-800p2  A=$-75.25p2 / $-400p2",
            "expenses:unused: [] / [] | [] / []  T=[] / []  A=[] / []",
            "expenses:food: $120.5p2 / $400p2 | [] / $400p2  T=$120.5p2 / $800p2  A=$60.25p2 / $400p2",
            "expenses:food:groceries: $120.5p2 / null | [] / null  T=$120.5p2 / []  A=$60.25p2 / []",
            "expenses:fun: $30p2 / null | [] / null  T=$30p2 / []  A=$15p2 / []",
            "expenses:rent: [] / null | $1000p2 / null  T=$1000p2 / []  A=$500p2 / []",
            "TOTAL: $0p2 / $0p2 | $0p2 / $0p2  T=$0p2 / $0p2  A=$0p2 / $0p2",
        ]
    );
}

const AUTO: &str = "\
= expenses:food
    (budget:food)   *-1

~ monthly from 2026-01
    expenses:food     $400
    assets:bank

2026-01-05 shop
    expenses:food   $120
    assets:bank
";

#[test]
fn auto_postings_and_forecasts_are_actual_postings() {
    assert_eq!(
        report(AUTO, &["--monthly", "--auto"]),
        [
            "dates: 2026-01-01",
            "<unbudgeted>: $-120p0 / null  T=$-120p0 / []  A=$-120p0 / []",
            "assets:bank: $-120p0 / $-400p0  T=$-120p0 / $-400p0  A=$-120p0 / $-400p0",
            "expenses:food: $120p0 / $400p0  T=$120p0 / $400p0  A=$120p0 / $400p0",
            "TOTAL: $-120p0 / $0p0  T=$-120p0 / $0p0  A=$-120p0 / $0p0",
        ]
    );
    assert_eq!(
        report(AUTO, &["--monthly", "--forecast=2026-01..2026-03"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "assets:bank: $-520p0 / $-400p0 | $-400p0 / $-400p0  T=$-920p0 / $-800p0  A=$-460p0 / $-400p0",
            "expenses:food: $520p0 / $400p0 | $400p0 / $400p0  T=$920p0 / $800p0  A=$460p0 / $400p0",
            "TOTAL: $0p0 / $0p0 | $0p0 / $0p0  T=$0p0 / $0p0  A=$0p0 / $0p0",
        ]
    );
}

#[test]
fn a_journal_of_rules_alone_reports_goals_only_for_a_given_period() {
    let text = "\
~ monthly from 2026-01 to 2026-03
    expenses:food  $10
    assets:bank
";
    let nothing = ["dates: open", "TOTAL: [] / null  T=[] / []  A=[] / []"];
    assert_eq!(report(text, &[]), nothing);
    assert_eq!(report(text, &["--monthly"]), nothing);
    assert_eq!(
        report(text, &["--monthly", "--begin=2026-01", "--end=2026-03"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "assets:bank: [] / $-10p0 | [] / $-10p0  T=[] / $-20p0  A=[] / $-10p0",
            "expenses:food: [] / $10p0 | [] / $10p0  T=[] / $20p0  A=[] / $10p0",
            "TOTAL: [] / $0p0 | [] / $0p0  T=[] / $0p0  A=[] / $0p0",
        ]
    );
}

#[test]
fn a_rule_with_no_from_is_phased_from_the_goal_start() {
    // The goals start where the monthly rule's period does, on Thursday
    // 2026-01-01, so the weekly goal falls on Thursdays: five in January.
    let text = "\
~ weekly
    (expenses:coffee)   $10

~ monthly
    (expenses:rent)   $900

2026-01-07 coffee
    expenses:coffee   $8
    assets:cash
";
    assert_eq!(
        report(text, &["--monthly", "--begin=2026-01", "--end=2026-03"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "<unbudgeted>: $-8p0 / null | [] / null  T=$-8p0 / []  A=$-4p0 / []",
            "expenses:coffee: $8p0 / $50p0 | [] / $40p0  T=$8p0 / $90p0  A=$4p0 / $45p0",
            "expenses:rent: [] / $900p0 | [] / $900p0  T=[] / $1800p0  A=[] / $900p0",
            "TOTAL: $0p0 / $950p0 | [] / $940p0  T=$0p0 / $1890p0  A=$0p0 / $945p0",
        ]
    );
}

#[test]
fn the_longest_rule_can_phase_a_monthly_goal_off_the_first() {
    // `every mon,thu` outranks `monthly`, so the goals start on Monday 01-05
    // and the monthly goal falls on the 5th: with -H, February holds both.
    let text = "\
~ monthly
    (expenses:food)   $300

~ every mon,thu
    (expenses:lunch)   $12

2026-01-07 lunch
    expenses:lunch   $11
    assets:cash

2026-02-03 groceries
    expenses:food   $280
    assets:cash
";
    assert_eq!(
        report(
            text,
            &[
                "--monthly",
                "--historical",
                "--begin=2026-02",
                "--end=2026-03"
            ]
        ),
        [
            "dates: 2026-02-01",
            "<unbudgeted>: $-291p0 / null  T=$-291p0 / null  A=$-291p0 / []",
            "expenses:food: $280p0 / $600p0  T=$280p0 / $600p0  A=$280p0 / $600p0",
            "expenses:lunch: $11p0 / $192p0  T=$11p0 / $192p0  A=$11p0 / $192p0",
            "TOTAL: $0p0 / $792p0  T=$0p0 / $792p0  A=$0p0 / $792p0",
        ]
    );
}

#[test]
fn a_fifth_weekday_a_month_lacks_falls_in_the_next_month() {
    // Fridays the 30th of January, then March 6th, April 3rd, May 1st and
    // 29th: none in February or June, two in May.
    let text = "\
~ every 5th friday
    (expenses:windows)   $30

2026-01-05 windows
    (expenses:windows)   $30
";
    assert_eq!(
        report(text, &["--monthly", "--begin=2026-01", "--end=2026-07"]),
        [
            "dates: 2026-01-01 2026-02-01 2026-03-01 2026-04-01 2026-05-01 2026-06-01",
            "expenses:windows: $30p0 / $30p0 | [] / [] | [] / $30p0 | [] / $30p0 | [] / $60p0 | [] / []  T=$30p0 / $150p0  A=$5p0 / $25p0",
            "TOTAL: $30p0 / $30p0 | [] / [] | [] / $30p0 | [] / $30p0 | [] / $60p0 | [] / []  T=$30p0 / $150p0  A=$5p0 / $25p0",
        ]
    );
}

#[test]
fn a_rule_postings_date_dates_every_goal_it_makes() {
    let text = "\
~ monthly from 2026-01
    (expenses:rent)   $900  ; date: 2026-01-15

2026-01-03 rent
    (expenses:rent)   $900

2026-02-03 rent
    (expenses:rent)   $950
";
    assert_eq!(
        report(text, &["--monthly", "--begin=2026-01", "--end=2026-03"]),
        [
            "dates: 2026-01-01 2026-02-01",
            "expenses:rent: $900p0 / $1800p0 | $950p0 / []  T=$1850p0 / $1800p0  A=$925p0 / $900p0",
            "TOTAL: $900p0 / $1800p0 | $950p0 / []  T=$1850p0 / $1800p0  A=$925p0 / $900p0",
        ]
    );
}

#[test]
fn a_rule_assertion_is_checked_over_the_goals_alone() {
    let text = "\
~ monthly from 2026-01
    expenses:savings   $100 = $100
    assets:bank

2026-01-03 save
    expenses:savings   $100
    assets:bank
";
    assert_eq!(
        report(text, &["--monthly", "--begin=2026-01", "--end=2026-02"]),
        [
            "dates: 2026-01-01",
            "assets:bank: $-100p0 / $-100p0  T=$-100p0 / $-100p0  A=$-100p0 / $-100p0",
            "expenses:savings: $100p0 / $100p0  T=$100p0 / $100p0  A=$100p0 / $100p0",
            "TOTAL: $0p0 / $0p0  T=$0p0 / $0p0  A=$0p0 / $0p0",
        ]
    );
    // The second month's goal makes $200, whatever the actual postings say.
    match run(text, &["--monthly", "--begin=2026-01", "--end=2026-03"]) {
        Err(CommandError::Invalid(why)) => assert_eq!(
            why,
            "0.journal:2: balance assertion failed in expenses:savings\n\
             In commodity $ at this point, excluding subaccounts, ignoring costs,\n\
             the asserted balance is:       $100\n\
             but the calculated balance is: $200\n\
             (difference: $-100)"
        ),
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn pivot_renames_the_actual_postings_and_never_the_goals() {
    let text = "\
~ monthly from 2026-01
    (shop)   $100

2026-01-05 shop
    expenses:food   $80
    assets:bank

2026-01-10 fun
    expenses:fun   $30
    assets:bank
";
    assert_eq!(
        report(text, &["--monthly", "--pivot=payee"]),
        [
            "dates: 2026-01-01",
            "shop: $0p0 / $100p0  T=$0p0 / $100p0  A=$0p0 / $100p0",
            "TOTAL: $0p0 / $100p0  T=$0p0 / $100p0  A=$0p0 / $100p0",
        ]
    );
    assert_eq!(
        report(text, &["--monthly", "--pivot=payee", "--empty"]),
        [
            "dates: 2026-01-01",
            "<unbudgeted>:fun: $0p0 / null  T=$0p0 / []  A=$0p0 / []",
            "shop: $0p0 / $100p0  T=$0p0 / $100p0  A=$0p0 / $100p0",
            "TOTAL: $0p0 / $100p0  T=$0p0 / $100p0  A=$0p0 / $100p0",
        ]
    );
}

#[test]
fn a_period_it_does_not_read_is_refused() {
    let text =
        "~ every last day of month\n    (expenses:a)  $1\n\n2026-01-05\n    (expenses:a)  $1\n";
    assert_eq!(
        refusal(text, &["--monthly"]),
        "balance --budget with the periodic rule `~ every last day of month`: its period isn't \
         read natively yet"
    );
}
