//! The reading step and `print`, on small invented journals. Every
//! expectation is hledger 2.0.99's answer to the same journal (2026-12-19);
//! the report oracle (`fixtures/oracle/reports`, the `reading-*` and
//! `print` cases) checks the same against committed hledger output.

use super::*;
use crate::decimal::Dec;
use crate::hledger::json;
use crate::model::{FindingKind, Journal, ParseFinding, Status};
use crate::report_options::{Command, FlagUse, OptionsError, ReportOptions, flags, interpret};

const TODAY: &str = "2026-12-19";

fn journal(name: &str, text: &str) -> Journal {
    crate::parse::parse_journal(text, name).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn options(flag_words: &[&str], query: &[&str]) -> Result<ReportOptions, OptionsError> {
    let flags: Vec<FlagUse> = flag_words
        .iter()
        .map(|word| {
            let long = word.strip_prefix("--").expect("a long flag");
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
    interpret(Command::Print, &flags, query, TODAY)
}

fn printed(files: &[&Journal], flag_words: &[&str], query: &[&str]) -> Vec<json::Transaction> {
    let options = options(flag_words, query).expect("options");
    over(print, files, &options).unwrap_or_else(|e| panic!("{e}"))
}

fn descriptions(transactions: &[json::Transaction]) -> Vec<&str> {
    transactions
        .iter()
        .map(|t| t.description.as_str())
        .collect()
}

fn accounts(txn: &json::Transaction) -> Vec<&str> {
    txn.postings.iter().map(|p| p.account.as_str()).collect()
}

const A: &str = "\
alias cash = assets:cash

= expenses:food
    (budget:food)  *-1

~ monthly from 2026-01  rent
    expenses:rent  $500
    assets:bank

2026-01-05 groceries
    expenses:food  $40
    cash

2026-03-01 a
    assets:bank  $100  = $100
    income
";

const B: &str = "\
~ monthly from 2026-01  * (U1) utilities
    expenses:utilities  $80
    assets:bank

2026-02-10 dinner
    expenses:food  $60
    cash

2026-03-01 b
    assets:bank  $5  = $5
    income

2026-04-01 b later
    expenses:misc  $2
    assets:bank
";

#[test]
fn each_file_keeps_its_own_aliases_rules_and_assertions() {
    let (a, b) = (journal("a.journal", A), journal("b.journal", B));
    let all = printed(&[&a, &b], &["--auto"], &[]);
    assert_eq!(
        descriptions(&all),
        ["groceries", "dinner", "a", "b", "b later"]
    );
    // a's alias and `=` rule reach a's groceries, not b's dinner.
    assert_eq!(
        accounts(&all[0]),
        ["expenses:food", "budget:food", "assets:cash"]
    );
    assert_eq!(accounts(&all[1]), ["expenses:food", "cash"]);
    // Each file's assertion saw its own postings alone, so both passed;
    // read as one file, b's `= $5` would fail at $105.
    let numbers: Vec<u64> = all.iter().map(|t| t.index).collect();
    assert_eq!(numbers, [1, 3, 2, 4, 5]);
}

#[test]
fn a_failing_balance_assertion_refuses_the_report() {
    let b = journal("b.journal", &B.replace("= $5", "= $6"));
    let error = over(print, &[&b], &options(&[], &[]).expect("options")).expect_err("refused");
    assert!(
        matches!(&error, CommandError::Invalid(message) if message.contains("$6")),
        "{error}"
    );
}

#[test]
fn what_hledger_refuses_on_every_read_refuses_the_report() {
    // hledger 2.0.99 refuses each of these on `print` (2026-12-19).
    for text in [
        "account a  ; type: Assets\n\n2024-01-01 x\n  a  $1\n  b\n",
        "assert none  assets:bank\n\n2024-01-01 x\n  assets:bank  $1\n  b\n",
    ] {
        let a = journal("a.journal", text);
        let error = over(print, &[&a], &options(&[], &[]).expect("options")).expect_err(text);
        assert!(matches!(error, CommandError::Invalid(_)), "{text}: {error}");
    }
}

#[test]
fn a_rule_with_only_a_balance_refuses_a_report_under_auto_alone() {
    // hledger 2.0.99, 2026-12-28.
    let a = journal(
        "a.journal",
        "2026-01-01 lunch\n    expenses:food  $11\n    assets:cash\n\n\
         = expenses:food\n    assets:cash  = $-11\n",
    );
    assert_eq!(descriptions(&printed(&[&a], &[], &[])), ["lunch"]);
    let error =
        over(print, &[&a], &options(&["--auto"], &[]).expect("options")).expect_err("refused");
    assert!(
        matches!(&error, CommandError::Invalid(message)
            if message.contains("Balance assignments and auto postings may not be combined")),
        "{error}"
    );
}

#[test]
fn csv_data_that_was_not_read_refuses_the_report() {
    // As hledger does when it can't convert the data either; as something
    // this engine can't answer when hledger might.
    for (kind, unsupported) in [
        (FindingKind::CsvInclude, false),
        (FindingKind::CsvUnread, true),
        (FindingKind::IncludeSkipped, true),
    ] {
        let mut a = journal("a.journal", A);
        a.findings.push(ParseFinding {
            kind,
            source_file: "a.journal".into(),
            line: 1,
            transaction: None,
            account: None,
            message: "why it wasn't".to_string(),
        });
        let error = over(print, &[&a], &options(&[], &[]).expect("options")).expect_err("refused");
        assert_eq!(error.unsupported().is_some(), unsupported, "{error}");
        assert!(
            error.to_string().contains("a.journal:1: why it wasn't"),
            "{error}"
        );
    }
}

#[test]
fn each_file_forecasts_from_the_day_after_its_own_last_entry() {
    let (a, b) = (journal("a.journal", A), journal("b.journal", B));
    let all = printed(
        &[&a, &b],
        &["--forecast", "--begin=2026-01-01", "--end=2026-06-01"],
        &[],
    );
    let dated: Vec<(&str, &str, u64)> = all
        .iter()
        .map(|t| (t.date.as_str(), t.description.as_str(), t.index))
        .collect();
    assert_eq!(
        dated,
        [
            ("2026-01-05", "groceries", 1),
            ("2026-02-10", "dinner", 5),
            ("2026-03-01", "a", 2),
            ("2026-03-01", "b", 6),
            // a's forecast is numbered before b's own entries.
            ("2026-04-01", "rent", 3),
            ("2026-04-01", "b later", 7),
            ("2026-05-01", "rent", 4),
            ("2026-05-01", "utilities", 8),
        ]
    );
    // The rule's mark and code are the forecast transaction's own.
    let utilities = &all[7];
    assert_eq!(
        (utilities.status, utilities.code.as_str()),
        (json::Status::Cleared, "U1")
    );
}

#[test]
fn an_explicit_forecast_period_may_start_before_the_last_entry() {
    let forecast = options(&["--forecast=2026-02..2026-04"], &["desc:rent"]).expect("options");
    // Forecast transactions count toward balance assertions: February's
    // rent makes a's `= $100` on March 1st fail, and hledger refuses.
    let a = journal("a.journal", A);
    let error = over(print, &[&a], &forecast).expect_err("refused");
    assert!(matches!(error, CommandError::Invalid(_)), "{error}");
    let a = journal("a.journal", &A.replace("  = $100", ""));
    let all = over(print, &[&a], &forecast).expect("printed");
    let dates: Vec<&str> = all.iter().map(|t| t.date.as_str()).collect();
    assert_eq!(dates, ["2026-02-01", "2026-03-01"]);
}

#[test]
fn alias_options_follow_the_files_own_aliases_in_order() {
    let a = journal("a.journal", &format!("account assets:bank\n{A}"));
    let options = options(
        &[
            "--alias=assets:cash=wallet",
            "--alias=assets:bank=bank",
            "--alias=/^bank/=checking",
        ],
        &[],
    )
    .expect("options");
    let loaded = load(&[&a], &LoadOptions::of(&options)).expect("loaded");
    let names: Vec<&str> = loaded.transactions[0]
        .postings
        .iter()
        .chain(&loaded.transactions[1].postings)
        .map(|p| p.account.0.as_str())
        .collect();
    assert_eq!(names, ["expenses:food", "wallet", "checking", "income"]);
    assert_eq!(loaded.accounts[0].name.0, "checking");
}

#[test]
fn time_entries_join_the_transactions_where_they_were_read() {
    let mut a = journal(
        "a.journal",
        "2026-01-02 x\n    a  $1\n    b\n\n2026-01-02 y\n    a  $2\n    b\n",
    );
    let mut entry = a.transactions[0].clone();
    entry.description = "time".to_string();
    // Read after one transaction, before the second.
    entry.index = crate::model::Tindex(1);
    a.time_transactions.push(entry);
    let all = printed(&[&a], &[], &[]);
    assert_eq!(descriptions(&all), ["x", "time", "y"]);
}

#[test]
fn print_matches_whole_transactions() {
    let a = journal(
        "a.journal",
        "\
2024-01-01 one
    assets:bank      $10
    ! expenses:food
    (budget:food)    $-10

2024-01-02 * two
    expenses:rent    $5  ; date:2024-02-05
    liabilities:card

2024-01-03 ! three
    [assets:bank]    $1
    [equity:x]
",
    );
    let shown = |flag_words: &[&str], query: &[&str]| {
        descriptions(&printed(&[&a], flag_words, query))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&[], &["not:assets"]), ["two"]);
    assert_eq!(shown(&[], &["assets", "not:food"]), ["three"]);
    // The transaction's own mark; a posting's doesn't count.
    assert_eq!(shown(&[], &["status:"]), ["one"]);
    assert_eq!(shown(&["--pending"], &[]), ["three"]);
    // `real:0` keeps all-virtual transactions; -R keeps the rest whole.
    assert_eq!(shown(&[], &["real:0"]), ["three"]);
    assert_eq!(shown(&["--real"], &[]), ["one", "two"]);
    let one = &printed(&[&a], &["--real"], &[])[0];
    assert_eq!(one.postings.len(), 3);
    // A posting's date doesn't place its transaction.
    assert!(shown(&[], &["date:2024-02"]).is_empty());
    assert_eq!(shown(&["--depth=1"], &[]), ["one", "two", "three"]);
}

/// The account rule in a `type:` term: `assets:bank:savings` is Cash by its
/// name although another account declares Cash (hledger alone stops that
/// guess), and a declared parent type outranks the name.
#[test]
fn print_type_terms_keep_guessing_a_type_some_account_declares() {
    let text = "\
account assets:bank:checking  ; type: C

2026-01-01 one
    assets:bank:checking    $10
    assets:bank:savings     $5
    income:pay

2026-01-02 two
    assets:bank:savings     $3
    income:pay
";
    let one_declared = journal("a.journal", text);
    let shown = |j: &Journal| {
        descriptions(&printed(&[j], &[], &["type:C"]))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&one_declared), ["one", "two"]);
    let base_declared = journal("b.journal", &format!("account assets  ; type: A\n{text}"));
    assert_eq!(shown(&base_declared), ["one"]);
}

#[test]
fn pivot_reads_posting_account_and_commodity_tags_before_the_transactions() {
    let a = journal(
        "a.journal",
        "\
account assets:bank  ; x: A
commodity $1.00  ; x: C

2024-01-01 one  ; x: T
    assets:bank      $10
    expenses:food    ; x: P
    equity:e         $-10
    income           0
",
    );
    let all = printed(&[&a], &["--pivot=x"], &[]);
    assert_eq!(accounts(&all[0]), ["A", "P", "C", "T"]);
    let missing = printed(&[&a], &["--pivot=nosuch"], &[]);
    assert_eq!(accounts(&missing[0]), ["-", "-", "-", "-"]);
}

#[test]
fn invert_negates_amounts_and_assertions_but_not_unit_costs() {
    let a = journal(
        "a.journal",
        "\
2024-01-01 one
    assets:usd      2 EUR @ $1.1
    assets:bank  = $5
    assets:cash
",
    );
    let all = printed(&[&a], &["--invert"], &[]);
    let usd = &all[0].postings[0].amount[0];
    assert_eq!(usd.quantity.floating_point(), -2.0);
    let cost = usd.cost.as_deref().expect("a cost");
    assert_eq!(cost.amount.quantity.floating_point(), 1.1);
    let bank = &all[0].postings[1];
    assert_eq!(bank.amount[0].quantity.floating_point(), -5.0);
    let assertion = bank.balance_assertion.as_ref().expect("an assertion");
    assert_eq!(assertion.amount.quantity.floating_point(), -5.0);
}

/// With `--date2`, the period reads secondary dates and orders by them; a
/// `date:` term still reads primary dates. Checked on hledger 2.0.99,
/// 2026-12-21.
#[test]
fn date2_selects_and_orders_by_secondary_dates() {
    let text = crate::commands::register::tests::SECONDARY;
    let books = journal("books.journal", text);
    let descriptions = |flags: &[&str], query: &[&str]| -> Vec<String> {
        printed(&[&books], flags, query)
            .into_iter()
            .map(|txn| format!("{} {}", txn.date, txn.description))
            .collect()
    };
    assert_eq!(
        descriptions(&["--date2", "--begin=2026-02-01"], &[]),
        ["2026-01-10 late", "2026-02-10 dated"]
    );
    assert_eq!(
        descriptions(&["--date2"], &["date:2026-02"]),
        ["2026-02-01 early", "2026-02-10 dated"]
    );
    assert_eq!(
        descriptions(&[], &["date2:2026-01"]),
        ["2026-01-20 plain", "2026-02-01 early"]
    );
}

#[test]
fn a_status_mark_on_a_rule_is_not_part_of_its_description() {
    let b = journal("b.journal", B);
    let (status, code, description) = b.periodic_transactions[0].header();
    assert_eq!(
        (status, code.as_str(), description),
        (Status::Cleared, "U1", "utilities")
    );
}

#[test]
fn an_inferred_leg_shows_every_digit_of_its_cost_or_eight_when_it_repeats() {
    let books = journal(
        "costs.journal",
        "\
commodity $1,000.00

2026-01-05 more digits than the cost
    assets:broker      0.5 ACME @ $1.255
    assets:cash

2026-01-06 fewer digits than the cost
    assets:broker      2 BETA @ $1.5
    assets:cash

2026-01-07 a lot bought for a total
    assets:broker      3 GAMA {{$500}}
    assets:cash
",
    );
    // What each inferred leg shows: its quantity at its display precision.
    let shown: Vec<Dec> = printed(&[&books], &[], &[])
        .iter()
        .map(|txn| {
            let amount = &txn.postings[1].amount[0];
            let precision = amount.style.as_ref().map_or(0, |style| style.precision);
            amount.quantity.rounded(precision).expect("rounds")
        })
        .collect();
    assert_eq!(
        shown,
        [
            Dec::new(-6275, 4),
            Dec::new(-30, 1),
            Dec::new(-50_000_000_000, 8)
        ]
    );
}

const CONVERSIONS: &str = "\
account equity:fx  ; type: V

2026-01-05 exchange
    assets:wallet       €200.00
    equity:fx          €-200.00
    equity:fx           $220.00
    assets:checking    $-220.00

2026-01-10 hotel
    expenses:lodging    €150.00 @ $1.12
    assets:checking

2026-04-09 fund
    assets:fund         9.216 FUND @ Rs1801.215277778
    assets:cash         Rs-16600.00
";

/// Each posting's amounts as `(quantity, commodity)`.
fn amounts(txn: &json::Transaction) -> Vec<Vec<(Dec, &str)>> {
    txn.postings
        .iter()
        .map(|p| {
            p.amount
                .iter()
                .map(|a| (a.quantity, a.commodity.as_str()))
                .collect()
        })
        .collect()
}

#[test]
fn infer_costs_gives_the_posting_a_conversion_pair_stands_for_the_other_amount() {
    let books = journal("conversions.journal", CONVERSIONS);
    let exchange = &printed(&[&books], &["--infer-costs"], &[])[0];
    // The euros come first, so they take the cost; the dollars stay bare.
    let cost = exchange.postings[0].amount[0]
        .cost
        .as_deref()
        .expect("an inferred cost");
    assert_eq!(cost.kind, crate::model::CostKind::Total);
    assert_eq!(
        (cost.amount.quantity, cost.amount.commodity.as_str()),
        (Dec::new(22_000, 2), "$")
    );
    assert!(exchange.postings[3].amount[0].cost.is_none());
    assert!(
        printed(&[&books], &[], &[])[0].postings[0].amount[0]
            .cost
            .is_none()
    );
}

#[test]
fn infer_equity_follows_each_cost_with_a_pair_in_the_declared_conversion_account() {
    let books = journal("conversions.journal", CONVERSIONS);
    let txns = printed(&[&books], &["--infer-equity"], &[]);
    // Written conversion postings already stand for the exchange's cost.
    assert_eq!(accounts(&txns[0]).len(), 4);
    assert_eq!(
        accounts(&txns[1]),
        [
            "expenses:lodging",
            "equity:fx:$-€",
            "equity:fx:$-€",
            "assets:checking"
        ]
    );
    assert_eq!(
        amounts(&txns[1])[1..3],
        [
            vec![(Dec::new(-15_000, 2), "€")],
            vec![(Dec::new(16_800, 2), "$")]
        ]
    );
    let generated = &txns[1].postings[1].tags;
    for hidden in ["_conversion-posting", "_generated-posting"] {
        assert!(generated.iter().any(|(name, _)| name == hidden), "{hidden}");
    }
}

#[test]
fn infer_equity_rounds_to_the_entrys_own_precision_and_goes_with_cost() {
    let books = journal("conversions.journal", CONVERSIONS);
    let fund = &printed(&[&books], &["--infer-equity"], &[])[2];
    // 9.216 × 1801.215277778 is 16600.000000002; the entry writes Rs to 2 places.
    assert_eq!(amounts(fund)[2], [(Dec::new(1_660_000, 2), "Rs")]);
    assert_eq!(accounts(fund)[1], "equity:fx:FUND-Rs");
    let at_cost = printed(&[&books], &["--infer-equity", "--cost"], &[]);
    assert!(at_cost.iter().all(|txn| txn.postings.len() <= 4));
}

const LOT_DETAIL: &str = "\
commodity ACME  ; lots:

P 2026-03-31 ACME $75.000

2026-01-01 buy
    assets:broker    10 ACME @ $50
    assets:cash

2026-01-02 buy again
    assets:broker    10 ACME @ $60
    assets:cash

2026-02-01 sell
    assets:broker   -15 ACME @ $70 = 5 ACME
    assets:cash
";

/// Invented books for `--pivot` on amounts, costs, commodities, the `type`
/// tag, status and code.
const PIVOTS: &str = "\
account assets            ; type: Asset
account assets:bank       ; type: cash
account liabilities       ; type: L
account expenses:food     ; type: X

commodity $1,000.00
commodity 1.000,00 EUR

2026-01-05 Coffee
    expenses:food        $4.50
    ! assets:bank

2026-01-06 * (C1) Lunch
    expenses:food        $12
    assets:bank

2026-01-09 Buy ACME
    assets:broker        10 ACME @ $1250.5
    assets:bank

2026-01-12 Sell ACME
    assets:broker        -3 ACME @@ $165
    assets:bank

2026-01-13 Give back
    assets:broker        -1 ACME @@ $-90
    assets:bank

2026-01-15 Change euros
    assets:euro          1.234,5 EUR @ $1.1
    assets:bank

2026-01-20 Groceries
    expenses:food        $62.10
    expenses:food        $0.40
    liabilities:card

2026-01-25 Mixed
    expenses:misc        $1
    expenses:misc        2 EUR
    assets:euro          -2 EUR
    assets:bank          $-1
";

#[test]
fn pivot_names_postings_as_hledger_names_them() {
    // `print --pivot F` with hledger 2.0.99 on these books.
    let books = journal("pivots.journal", PIVOTS);
    let names = |field: &str, description: &str| -> Vec<Vec<String>> {
        let flag = format!("--pivot={field}");
        let query = format!("desc:{description}");
        printed(&[&books], &[flag.as_str()], &[query.as_str()])
            .iter()
            .map(|txn| accounts(txn).into_iter().map(str::to_string).collect())
            .collect()
    };
    // A quantity's own digits; a product drops trailing zeros.
    assert_eq!(names("amt", "euros"), [["1234.5", "-1357.95"]]);
    assert_eq!(names("amt", "groceries"), [["62.10", "0.40", "-62.50"]]);
    // A cost in the commodity's style, with the digits and sign written.
    assert_eq!(names("cost", "buy"), [["@ $1,250.5", "-"]]);
    assert_eq!(names("cost", "sell"), [["@@ $165", "-"]]);
    assert_eq!(names("cost", "give"), [["@@ $-90", "-"]]);
    assert_eq!(names("cost", "euros"), [["@ $1.1", "-"]]);
    assert_eq!(names("comm", "mixed"), [["$", "EUR", "EUR", "$"]]);
    // A type tag's value as its code; an untyped account has none.
    assert_eq!(names("type", "groceries"), [["X", "X", "L"]]);
    assert_eq!(names("type", "buy"), [["A", "C"]]);
    assert_eq!(names("type", "mixed"), [["-", "-", "A", "C"]]);
    // The transaction's status and code, `-` when it has none.
    assert_eq!(names("status", "coffee|lunch"), [["-", "-"], ["*", "*"]]);
    assert_eq!(names("code", "coffee|lunch"), [["-", "-"], ["C1", "C1"]]);
    assert_eq!(names("type:amt", "coffee"), [["X:4.50", "C:-4.50"]]);
}

#[test]
fn a_total_cost_written_negative_is_negated_on_a_negative_amount() {
    // hledger 2.0.99 balances `-1 ACME @@ $-90` with `$-90` (it costs $90),
    // and `-3 ACME @@ $165` with `$165`.
    let books = journal("pivots.journal", PIVOTS);
    let balancing = |description: &str| {
        let query = format!("desc:{description}");
        let txn = &printed(&[&books], &[], &[query.as_str()])[0];
        txn.postings[1].amount[0].quantity.floating_point()
    };
    assert_eq!(balancing("give"), -90.0);
    assert_eq!(balancing("sell"), 165.0);
}

#[test]
fn lots_shows_each_lot_then_the_carrier_of_the_balance_assertion() {
    let books = journal("lots.journal", LOT_DETAIL);
    let sale = &printed(&[&books], &["--lots"], &["desc:sell"])[0];
    // The `P` amount's three places name the lots, as hledger names them.
    assert_eq!(
        accounts(sale),
        [
            "assets:broker:{2026-01-01, $50.000}",
            "assets:broker:{2026-01-02, $60.000}",
            "assets:broker",
            "assets:cash",
            "revenues:gain"
        ]
    );
    let tags = |at: usize| -> Vec<&str> {
        sale.postings[at]
            .tags
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    };
    assert_eq!(tags(0), ["_ptype", "lots", "_lotsplit-posting"]);
    assert_eq!(tags(2), ["_generated-posting", "_lot-parent-assertion"]);
    assert!(sale.postings[0].balance_assertion.is_none());
    assert!(sale.postings[2].balance_assertion.is_some());
    // Without --lots, one posting in the account as written.
    assert_eq!(
        accounts(&printed(&[&books], &[], &["desc:sell"])[0])[0],
        "assets:broker"
    );
}

/// A `@@` total is given as written, negated on a negative amount, whatever
/// sign it was written with (`hledger print -O json`, 2.0.99, 2026-12-27).
#[test]
fn print_gives_a_total_cost_the_sign_hledger_does() {
    let books = journal(
        "costs.journal",
        "\
2026-01-01 bought at a negative total
    assets:e   10 EUR @@ $-11
    assets:u  $11

2026-01-02 sold at a negative total
    assets:e  -10 EUR @@ $-11
    assets:u  $-11

2026-01-03 sold
    assets:e  -10 EUR @@ $11
    assets:u  $11
",
    );
    let totals: Vec<f64> = printed(&[&books], &[], &[])
        .iter()
        .filter_map(|txn| txn.postings[0].amount[0].cost.as_deref())
        .map(|cost| cost.amount.quantity.floating_point())
        .collect();
    assert_eq!(totals, [-11.0, 11.0, -11.0]);
}

/// hledger works out tags and account types in each `-f` file, before
/// joining them: a file's declarations give no tags to another's postings,
/// and an account's type is the one the last file to find any gives it.
#[test]
fn each_file_s_declarations_give_tags_and_types_to_itself() {
    let declares = journal(
        "declares.journal",
        "account pantry  ; type: X, need: yes\n\
         account assets:wallet  ; type: C\n\
         commodity 1. mi  ; unit: distance\n\
         \n\
         2026-01-01 mine\n    pantry  $1\n    assets:wallet\n\
         \n\
         2026-01-02 my ride\n    trips  1 mi\n    trips:log\n",
    );
    let uses = journal(
        "uses.journal",
        "account pantry  ; shop: local\n\
         \n\
         2026-01-03 theirs\n    pantry  $2\n    assets:wallet\n\
         \n\
         2026-01-04 their ride\n    trips  2 mi\n    trips:log\n",
    );
    let shown = |files: &[&Journal], query: &str| -> Vec<String> {
        printed(files, &[], &[query])
            .into_iter()
            .map(|txn| txn.description)
            .collect()
    };
    let either: [[&Journal; 2]; 2] = [[&declares, &uses], [&uses, &declares]];
    for files in &either {
        assert_eq!(shown(files, "tag:need"), ["mine"]);
        assert_eq!(shown(files, "tag:shop"), ["theirs"]);
        assert_eq!(shown(files, "tag:unit"), ["my ride"]);
        // `uses` finds no type for `pantry`, so the other's stands.
        assert_eq!(shown(files, "type:X"), ["mine", "theirs"]);
    }
    // `uses` reads `assets:wallet` as an asset by its name.
    assert_eq!(shown(&either[0], "type:C"), Vec::<String>::new());
    assert_eq!(shown(&either[1], "type:C"), ["mine", "theirs"]);

    let theirs = &printed(&either[0], &[], &["desc:theirs"])[0];
    assert_eq!(
        theirs.postings[0].tags,
        [("shop".to_string(), "local".to_string())]
    );
}

/// An account declared in both files is one declaration with both files'
/// tags, for `--declared` and the account an unrealised gain goes to: of two
/// types, the one hledger takes of a repeated directive's.
#[test]
fn an_account_declared_in_both_files_joins_its_declarations() {
    let equity = journal("equity.journal", "account e:gain  ; type: E, k: 1\n");
    let gains = journal("gains.journal", "account e:gain  ; type: U, j: 2\n");
    let options = options(&[], &[]).expect("options");
    for files in [[&equity, &gains], [&gains, &equity]] {
        let joined = load(&files, &LoadOptions::of(&options)).expect("loaded");
        assert_eq!(joined.accounts.len(), 1);
        let tags = &joined.accounts[0].tags;
        let first_type = tags.iter().find(|(name, _)| name == "type");
        assert_eq!(first_type.map(|(_, value)| value.as_str()), Some("U"));
        for name in ["k", "j"] {
            assert!(tags.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

/// A file that declares an account's type doesn't find that type in other
/// accounts' names, so it leaves theirs to the other file.
#[test]
fn a_type_one_file_declares_is_not_found_in_its_other_names() {
    let cash = journal(
        "cash.journal",
        "account assets:wallet  ; type: C\n\n2026-01-01 one\n    assets:wallet  $1\n    x\n",
    );
    let shares = journal(
        "shares.journal",
        "account assets:shares  ; type: A\n\n2026-01-02 two\n    assets:wallet  $2\n    x\n",
    );
    for files in [[&cash, &shares], [&shares, &cash]] {
        assert_eq!(printed(&files, &[], &["type:C"]).len(), 2);
    }
}

/// A generated posting takes its own file's tags, and its account's type
/// from whichever file finds one: the file whose rule makes it doesn't.
#[test]
fn a_rule_s_postings_get_their_file_s_tags_and_the_other_s_type() {
    let declares = journal(
        "declares.journal",
        "account assets:envelope  ; type: C, kind: saved\n",
    );
    let rule = journal(
        "rule.journal",
        "= expenses:food\n    (assets:envelope)  *-1\n\
         \n\
         2026-01-01 lunch\n    expenses:food  $4\n    equity:x\n",
    );
    let shown = |query: &str| printed(&[&declares, &rule], &["--auto"], &[query]).len();
    assert_eq!(shown("type:C"), 1);
    assert_eq!(shown("tag:kind"), 0);
}

/// Books where every option [`load`] reads changes something: lots, rules of
/// both kinds, an inferred cost, a written one, conversion postings, an
/// `assert`ed balance.
const EVERYTHING: &str = "\
commodity AAA  ; lots: FIFO
account equity:conversion  ; type: V

= expenses:food
    (budget:food)  *-1

~ monthly from 2026-02
    expenses:rent  $500
    assets:bank

2026-01-01 open
    assets:bank  $5000
    equity:opening

2026-01-02 buy
    assets:shares  10 AAA {$10}
    assets:bank  $-100

2026-01-03 buy more
    assets:shares  10 AAA {$20}
    assets:bank  $-200

2026-01-04 sell
    assets:shares  -15 AAA {} @ $30
    assets:bank  $450
    revenues:gains

2026-01-05 groceries
    expenses:food  $40
    assets:bank

2026-01-06 change
    assets:euros  90 EUR
    assets:bank  $-100

2026-01-07 more change
    assets:pounds  80 GBP
    equity:conversion  -80 GBP
    equity:conversion  $100
    assets:bank  $-100

2026-01-08 at a price
    assets:yen  1000 JPY @@ $7
    assets:bank  $-7
";

/// Reports share the journal [`Loads`] read for the first of them. Whatever
/// the options, and in whatever order they come, each gets the answer it gets
/// alone.
#[test]
fn a_shared_journal_gives_every_report_its_own_answer() {
    let words: [&[&str]; 20] = [
        &[],
        &["--cost"],
        &["--auto"],
        &["--forecast"],
        &["--forecast=2026-03-01..2026-05-01"],
        &["--forecast", "--end=2026-04-01"],
        &["--forecast", "--begin=2026-03-01"],
        &["--begin=2026-01-03"],
        &["--infer-costs"],
        &["--infer-equity"],
        &["--infer-equity", "--cost"],
        &["--infer-costs", "--infer-equity"],
        &["--lots"],
        &["--lots", "--cost"],
        &["--alias=assets=things"],
        &["--alias=assets=things", "--alias=expenses=costs"],
        &["--auto", "--forecast"],
        &["--auto", "--cost"],
        &["--market"],
        &["--monthly"],
    ];
    let every = journal("every.journal", EVERYTHING);
    let plain = journal("plain.journal", B);
    let timed = journal(
        "timed.journal",
        "2026-01-01 a\n    x  1\n    y\n\n2026-01-02 b\n    x  $1\n    y\n",
    );
    for files in [
        vec![&every],
        vec![&plain],
        vec![&timed],
        vec![&every, &plain],
        vec![&plain, &every],
    ] {
        let shared = Loads::default();
        let mut differ = std::collections::BTreeSet::new();
        for round in 0..2 {
            for flag_words in words {
                for command in [
                    Command::Print,
                    Command::Balance,
                    Command::BalanceSheetEquity,
                ] {
                    let options = ReportOptions {
                        command,
                        ..options(flag_words, &[]).expect("options")
                    };
                    let alone = run(&files, &options);
                    assert!(alone.is_ok(), "{command:?} {flag_words:?}: {alone:?}");
                    assert_eq!(
                        shared.run(&files, &options),
                        alone,
                        "{command:?} {flag_words:?}, round {round}"
                    );
                    differ.insert(format!("{alone:?}"));
                }
            }
        }
        if files[0] == &every {
            assert!(
                differ.len() > 25,
                "the options change the answers: {}",
                differ.len()
            );
        }
    }
}

/// A refusal is each report's own too: the same books refuse one and not
/// another.
#[test]
fn a_shared_refusal_stays_with_the_options_it_is_for() {
    // The `=` rule breaks the assertion.
    let books = journal(
        "books.journal",
        "= a\n    b  *1\n\n2026-01-01 x\n    a  $1\n    b  $-1  = $-1\n    c  $0\n",
    );
    let shared = Loads::default();
    for (flag_words, refused) in [
        (&[] as &[&str], false),
        (&["--auto"], true),
        (&["--alias=/(/=x"], true),
        (&[], false),
        (&["--auto"], true),
    ] {
        let options = options(flag_words, &[]).expect("options");
        assert_eq!(
            shared.run(&[&books], &options).map_err(|e| e.to_string()),
            run(&[&books], &options).map_err(|e| e.to_string()),
            "{flag_words:?}"
        );
        assert_eq!(
            shared.run(&[&books], &options).is_err(),
            refused,
            "{flag_words:?}"
        );
    }
}

/// Plain books are read as they were parsed, with no copy made.
#[test]
fn books_that_nothing_changes_are_not_copied() {
    let books = journal(
        "books.journal",
        "= x\n    (y)  *1\n\n~ monthly\n    x  $1\n    y\n\n2026-01-01 a\n    x  $1\n    z\n",
    );
    let borrowed = |words: &[&str]| {
        let options = LoadOptions::of(&options(words, &[]).expect("options"));
        matches!(
            load(&[&books], &options).expect("loaded"),
            std::borrow::Cow::Borrowed(_)
        )
    };
    assert!(borrowed(&[]));
    assert!(borrowed(&["--cost"]));
    assert!(!borrowed(&["--auto"]));
    assert!(!borrowed(&["--forecast"]));
}
