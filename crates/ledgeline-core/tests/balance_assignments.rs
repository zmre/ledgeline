//! Balance ASSIGNMENT parity tests: a posting with no amount, only a balance
//! assertion (`liabilities:card  = $0`), whose amount hledger computes from the
//! running balance.
//!
//! Every case was run against real hledger 2.0 and 1.52.4 (mac-aarch64),
//! 2026-12-04, with the command named in the test (`print -x`, `print -x
//! --forecast=…`, `bal --budget`); the two versions agree on every one. Before
//! this suite a transaction with an assignment and an elided leg refused the
//! whole journal ("more than one posting with no amount"), and so did a `~`
//! rule holding one.
//!
//! | case                                         | hledger            | ledgeline |
//! |----------------------------------------------|--------------------|-----------|
//! | assignment + elided leg                      | amounts computed   | parity |
//! | assignment, rest explicit and balanced       | accepted           | parity |
//! | assignment, rest explicit, unbalanced        | unbalanced error   | unbalanced finding |
//! | `==` / `=*` / `==*`                          | per operator       | parity |
//! | two assignments + elided leg                 | accepted           | parity |
//! | assignment already met                       | no amount          | parity |
//! | asserted cost                                | amount at cost     | parity |
//! | virtual and balanced-virtual assignments     | accepted           | parity |
//! | assignment with a `date:` tag                | error              | parse error |
//! | assignment with a `date2:` tag               | accepted           | parity |
//! | assignment to an `=`-rule account            | error (even no --auto) | parse error |
//! | assignment + two elided legs                 | error              | parse error |
//! | dated other leg in an assigned transaction   | read at txn date   | parity |
//! | `~` rule under `--forecast`                  | per occurrence     | parity |
//! | `~` rule under `bal --budget`                | goals-only journal | parity |
//! | `~` rule with a dated assignment             | error on forecast  | parity |

use ledgeline_core::assertions::check_balance_assertions;
use ledgeline_core::edit::{InsertPosition, JournalEditor};
use ledgeline_core::model::{Amount, Transaction};
use ledgeline_core::parse::check_transaction_balances;
use ledgeline_core::reports::budget::{BudgetOpts, budget_report, forecast_rule_transactions};
use ledgeline_core::reports::periods::Interval;
use ledgeline_core::{Dec, Journal, parse_journal};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn journal(text: &str) -> Journal {
    parse_journal(text, "/tmp/assignments.journal").expect("journal parses")
}

fn refusal(text: &str) -> String {
    match parse_journal(text, "/tmp/assignments.journal") {
        Ok(_) => panic!("expected the journal to be refused"),
        Err(error) => error.to_string(),
    }
}

/// An amount as hledger's `print -x` writes it, near enough: `$-200`,
/// `-5 EUR`, `100 EUR @ $1.10`.
fn show(amount: &Amount) -> String {
    let number = number(amount.quantity);
    let symbol = amount.commodity.as_str();
    let base = if symbol.chars().all(char::is_alphabetic) && !symbol.is_empty() {
        format!("{number} {symbol}")
    } else {
        format!("{symbol}{number}")
    };
    match &amount.cost {
        Some(cost) => format!("{base} @ {}", show(&cost.amount)),
        None => base,
    }
}

/// `quantity` at its own places: `-200`, `110.00`.
fn number(quantity: Dec) -> String {
    let digits = quantity.mantissa.unsigned_abs().to_string();
    let places = quantity.places as usize;
    let padded = format!("{digits:0>width$}", width = places + 1);
    let (int, frac) = padded.split_at(padded.len() - places);
    let sign = if quantity.mantissa < 0 { "-" } else { "" };
    if places == 0 {
        format!("{sign}{int}")
    } else {
        format!("{sign}{int}.{frac}")
    }
}

/// Each posting of `txn` as `account amount[, amount]`, `0` for none.
fn postings(txn: &Transaction) -> Vec<String> {
    txn.postings
        .iter()
        .map(|posting| {
            let amounts: Vec<String> = posting.amounts.iter().map(show).collect();
            let amounts = if amounts.is_empty() {
                "0".to_string()
            } else {
                amounts.join(", ")
            };
            format!("{} {amounts}", posting.account.0)
        })
        .collect()
}

/// The postings of the transaction described `description`.
fn postings_of(journal: &Journal, description: &str) -> Vec<String> {
    let txn = journal
        .transactions
        .iter()
        .find(|txn| txn.description == description)
        .unwrap_or_else(|| panic!("no transaction {description:?}"));
    postings(txn)
}

fn assert_no_assertion_failures(journal: &Journal) {
    let failures = check_balance_assertions(journal).expect("no overflow");
    assert!(failures.is_empty(), "{failures:?}");
}

fn assert_balanced(journal: &Journal) {
    let unbalanced = check_transaction_balances(journal).expect("no overflow");
    assert!(unbalanced.is_empty(), "{unbalanced:?}");
}

const OPEN: &str = "2026-01-01 open
    assets:a   $1000
    liabilities:card   $-200
    equity:opening
";

// ---------------------------------------------------------------------------
// Transactions
// ---------------------------------------------------------------------------

/// The bug report: an assignment beside an elided leg. `hledger print -x`:
/// `assets:a $-200`, `liabilities:card $200 = $0`.
#[test]
fn an_assignment_beside_an_elided_leg_is_computed_then_balanced() {
    let j = journal(&format!(
        "{OPEN}\n2026-01-20 pay\n    assets:a\n    liabilities:card   = $0\n"
    ));
    assert_eq!(
        postings_of(&j, "pay"),
        ["assets:a $-200", "liabilities:card $200"]
    );
    let pay = &j.transactions[1];
    assert!(pay.postings[1].is_balance_assignment());
    assert!(pay.postings[0].elided && !pay.postings[0].is_balance_assignment());
    assert_no_assertion_failures(&j);
    assert_balanced(&j);
}

/// With every other leg explicit the transaction must balance as it stands:
/// hledger accepts `pay ok` and refuses `pay bad` as unbalanced by $50 (card
/// `$100 = $100`, assets `$-50`); Ledgeline reports it unbalanced.
#[test]
fn with_the_rest_explicit_the_transaction_must_balance() {
    let j = journal(&format!(
        "{OPEN}
2026-01-20 pay ok
    assets:a   $-200
    liabilities:card   = $0

2026-01-21 pay bad
    assets:a   $-50
    liabilities:card   = $100
"
    ));
    assert_eq!(
        postings_of(&j, "pay ok"),
        ["assets:a $-200", "liabilities:card $200"]
    );
    assert_eq!(
        postings_of(&j, "pay bad"),
        ["assets:a $-50", "liabilities:card $100"]
    );
    let unbalanced = check_transaction_balances(&j).expect("no overflow");
    assert_eq!(unbalanced.len(), 1);
    assert_eq!(unbalanced[0].transaction_date, "2026-01-21");
    assert_no_assertion_failures(&j);
}

/// `==` zeroes every other commodity of the account's own balance; `=*`
/// compares the subaccount-inclusive balance; `==*` both. `hledger print -x
/// date:2026-01-20-` on hledger 2.0 and 1.52.
#[test]
fn each_operator_computes_against_its_own_balance() {
    let j = journal(
        "2026-01-01 open
    assets:a   $1000
    assets:a   5 EUR
    assets:a:sub  $30
    equity:opening

2026-01-20 total
    assets:a   == $500
    equity:x

2026-01-21 inclusive
    assets:a   =* $100
    equity:x

2026-01-22 total inclusive
    assets:a   ==* $10
    equity:x
",
    );
    assert_eq!(
        postings_of(&j, "total"),
        ["assets:a $-500, -5 EUR", "equity:x $500, 5 EUR"]
    );
    assert_eq!(
        postings_of(&j, "inclusive"),
        ["assets:a $-430", "equity:x $430"]
    );
    assert_eq!(
        postings_of(&j, "total inclusive"),
        ["assets:a $-90", "equity:x $90"]
    );
    assert_no_assertion_failures(&j);
}

/// `==*` reads EVERY commodity of the inclusive balance, so a subaccount's
/// GBP is negated on the parent (`assets:a $-90, -3 GBP ==* $10`).
#[test]
fn a_total_inclusive_assignment_zeroes_subaccount_commodities_on_the_parent() {
    let j = journal(
        "2026-01-01 open
    assets:a   $100
    assets:a:sub   3 GBP
    equity:opening

2026-01-20 total inclusive
    assets:a   ==* $10
    equity:x
",
    );
    assert_eq!(
        postings_of(&j, "total inclusive"),
        ["assets:a $-90, -3 GBP", "equity:x $90, 3 GBP"]
    );
}

#[test]
fn two_assignments_and_an_elided_leg() {
    let j = journal(&format!(
        "{OPEN}
2026-01-20 two
    assets:a   = $500
    liabilities:card   = $0
    equity:x
"
    ));
    assert_eq!(
        postings_of(&j, "two"),
        ["assets:a $-500", "liabilities:card $200", "equity:x $300"]
    );
    assert_balanced(&j);
}

/// An assignment the balance already meets has no amount (`pamount: []`),
/// and neither does the leg balancing it.
#[test]
fn an_assignment_already_met_has_no_amount() {
    let j = journal(&format!(
        "{OPEN}\n2026-01-20 met\n    assets:a   = $1000\n    equity:x\n"
    ));
    assert_eq!(postings_of(&j, "met"), ["assets:a 0", "equity:x 0"]);
}

/// `= 100 EUR @ $1.10`: the computed amount carries the cost, so the other
/// leg is `$-110.00`.
#[test]
fn an_asserted_cost_rides_on_the_computed_amount() {
    let j = journal(
        "2026-01-01 open
    assets:a   $1000
    equity:opening

2026-01-20 cost
    assets:eur   = 100 EUR @ $1.10
    assets:a
",
    );
    assert_eq!(
        postings_of(&j, "cost"),
        ["assets:eur 100 EUR @ $1.10", "assets:a $-110"]
    );
    // Shown at the cost's two places, as hledger shows `$-110.00`.
    assert_eq!(j.transactions[1].postings[1].amounts[0].style.precision, 2);
}

#[test]
fn virtual_and_balanced_virtual_assignments() {
    let j = journal(
        "2026-01-01 open
    assets:a   $1000
    (budget:x)   $50
    [assets:b]   $10
    [equity:v]   $-10
    equity:opening

2026-01-20 virtual
    (budget:x)   = $0
    [assets:b]   = $0
    [equity:v]
",
    );
    assert_eq!(
        postings_of(&j, "virtual"),
        ["budget:x $-50", "assets:b $-10", "equity:v $10"]
    );
}

/// hledger: "Balance assignments and custom posting dates may not be
/// combined." A `date2:` tag is fine.
#[test]
fn a_dated_assignment_is_refused_but_date2_is_not() {
    let message = refusal(&format!(
        "{OPEN}\n2026-01-20 x\n    assets:a\n    liabilities:card   = $0  ; date: 2026-01-25\n"
    ));
    assert!(
        message.contains("Balance assignments and custom posting dates may not be combined"),
        "{message}"
    );
    assert!(
        message.contains(":8:"),
        "names the posting's line: {message}"
    );

    let j = journal(&format!(
        "{OPEN}\n2026-01-20 x\n    liabilities:card   = $0  ; date2: 2026-01-25\n    assets:a\n"
    ));
    assert_eq!(
        postings_of(&j, "x"),
        ["liabilities:card $200", "assets:a $-200"]
    );
}

/// hledger refuses an assignment to an account an `=` rule posts to — even
/// without `--auto`, and even when the rule matches nothing. Only the exact
/// account: an inclusive assignment on its parent is fine.
#[test]
fn an_assignment_to_an_auto_posted_account_is_refused() {
    let message = refusal(
        "= expenses:nothing
    liabilities:tax:sub   *0.1
    equity:tax       *-0.1

2026-01-20 pay tax
    liabilities:tax:sub   = $0
    assets:a
",
    );
    assert!(
        message.contains("Balance assignments and auto postings may not be combined"),
        "{message}"
    );

    let j = journal(
        "= expenses:nothing
    liabilities:tax:sub   *0.1
    equity:tax       *-0.1

2026-01-20 pay tax
    liabilities:tax   =* $0
    assets:a
",
    );
    assert_eq!(
        postings_of(&j, "pay tax"),
        ["liabilities:tax 0", "assets:a 0"]
    );
}

/// hledger: "There can't be more than one real posting with no amount."
#[test]
fn an_assignment_beside_two_elided_legs_is_refused() {
    let message = refusal(&format!(
        "{OPEN}\n2026-01-20 x\n    liabilities:card   = $0\n    assets:a\n    assets:b\n"
    ));
    assert!(
        message.contains("more than one posting with no amount"),
        "{message}"
    );
}

/// hledger evaluates a transaction holding an assignment as one unit at its
/// own date: the `date:`-tagged other leg counts on 01-20, so the 01-22
/// assertion `assets:a = $800` holds.
#[test]
fn an_assigned_transaction_is_evaluated_whole_at_its_date() {
    let j = journal(&format!(
        "{OPEN}
2026-01-20 pay
    assets:a     ; date: 2026-01-25
    liabilities:card   = $0

2026-01-22 check
    assets:a   $0 = $800
    equity:x
"
    ));
    assert_eq!(
        postings_of(&j, "pay"),
        ["assets:a $-200", "liabilities:card $200"]
    );
    assert_no_assertion_failures(&j);
}

/// Date order, not file order: a later-written, earlier-dated charge is in
/// the payment (`$250`).
#[test]
fn assignments_read_the_balance_in_date_order() {
    let j = journal(&format!(
        "{OPEN}
2026-01-20 pay
    assets:a
    liabilities:card   = $0

2026-01-10 earlier charge
    liabilities:card   $-50
    equity:x
"
    ));
    assert_eq!(
        postings_of(&j, "pay"),
        ["assets:a $-250", "liabilities:card $250"]
    );
    assert_no_assertion_failures(&j);
}

// ---------------------------------------------------------------------------
// `~` rules: --forecast
// ---------------------------------------------------------------------------

/// The user's rule, which used to refuse the whole journal. `hledger print
/// -x --forecast=2026-01-01..2026-03-01`: the first payment clears the
/// opening `$200`, the next has nothing left to pay.
const USER_RULE: &str = "
~ every 20th day  Chase | pay immediately for the billing cycle ending today (since last ~19th)
    assets:a
    liabilities:card          = $0
";

#[test]
fn the_users_periodic_assignment_parses_and_forecasts() {
    let j = journal(&format!("{OPEN}{USER_RULE}"));
    let rule = &j.periodic_transactions[0];
    assert!(rule.has_balance_assignments());
    assert_eq!(rule.elided, Some(0), "the counter is the elided leg");
    assert!(
        rule.postings
            .iter()
            .all(|posting| posting.amounts.is_empty()),
        "nothing is inferred before an occurrence's balance is known"
    );

    let forecast = forecast_rule_transactions(&j, "2026-01-01", "2026-02-28").expect("forecasts");
    let got: Vec<(String, Vec<String>)> = forecast
        .iter()
        .map(|txn| (txn.date.clone(), postings(txn)))
        .collect();
    assert_eq!(
        got,
        [
            (
                "2026-01-20".to_string(),
                vec![
                    "assets:a $-200".to_string(),
                    "liabilities:card $200".to_string()
                ]
            ),
            (
                "2026-02-20".to_string(),
                vec!["assets:a 0".to_string(), "liabilities:card 0".to_string()]
            ),
        ]
    );
}

/// Each occurrence reads history AND earlier occurrences, a real transaction
/// included in the month it falls in. `hledger print -x
/// --forecast=2026-01-01..2026-04-01 tag:generated-transaction`: payments of
/// $230, $37 ($30 forecast + $7 real), $30.
#[test]
fn forecast_assignments_read_history_and_earlier_occurrences() {
    let j = journal(&format!(
        "{OPEN}
~ monthly from 2026-01-05  spend
    expenses:food   $30
    liabilities:card

~ every 20th day  pay
    assets:a
    liabilities:card          = $0

2026-02-10 real
    expenses:food   $7
    liabilities:card
"
    ));
    let forecast = forecast_rule_transactions(&j, "2026-01-01", "2026-03-31").expect("forecasts");
    let payments: Vec<(String, Vec<String>)> = forecast
        .iter()
        .filter(|txn| txn.description == "pay")
        .map(|txn| (txn.date.clone(), postings(txn)))
        .collect();
    let expect = |date: &str, paid: &str| {
        (
            date.to_string(),
            vec![
                format!("assets:a $-{paid}"),
                format!("liabilities:card ${paid}"),
            ],
        )
    };
    assert_eq!(
        payments,
        [
            expect("2026-01-20", "230"),
            expect("2026-02-20", "37"),
            expect("2026-03-20", "30")
        ]
    );
    // The generated spend is balanced as before.
    assert_eq!(
        postings(&forecast[0]),
        ["expenses:food $30", "liabilities:card $-30"]
    );
}

/// On one date a real transaction comes before a generated one, and
/// generated ones keep rule order: the `pay` rule, written first, does not see
/// the same-day forecast spend but does see the same-day real one ($35).
#[test]
fn same_day_order_is_real_then_rule_order() {
    let j = journal(
        "~ monthly from 2026-01-20  pay
    assets:a
    liabilities:card   = $0

~ monthly from 2026-01-20  spend
    expenses:food   $30
    liabilities:card

2026-01-01 open
    liabilities:card   $-200
    equity:opening

2026-02-20 real spend same day
    expenses:food   $5
    liabilities:card
",
    );
    let forecast = forecast_rule_transactions(&j, "2026-01-01", "2026-02-28").expect("forecasts");
    let paid: Vec<String> = forecast
        .iter()
        .filter(|txn| txn.description == "pay")
        .map(|txn| show(&txn.postings[1].amounts[0]))
        .collect();
    assert_eq!(paid, ["$200", "$35"]);
}

/// A rule's dated assignment does not stop the journal from opening (hledger
/// reads it fine without `--forecast`), but it cannot be forecast.
#[test]
fn a_rules_dated_assignment_is_refused_only_when_forecast() {
    let j = journal(&format!(
        "{OPEN}
~ monthly from 2026-01-01  x
    liabilities:card   = $0  ; date: 2026-01-25
    assets:a
"
    ));
    let error = forecast_rule_transactions(&j, "2026-01-01", "2026-02-28")
        .expect_err("hledger refuses to forecast it");
    assert!(
        error
            .to_string()
            .contains("Balance assignments and custom posting dates may not be combined"),
        "{error}"
    );
}

// ---------------------------------------------------------------------------
// `~` rules: --budget
// ---------------------------------------------------------------------------

fn budget_goals(j: &Journal, end: &str, count: usize) -> Vec<(String, Vec<String>)> {
    let report = budget_report(
        &j.transactions,
        &j.periodic_transactions,
        &BudgetOpts {
            end,
            interval: Interval::Monthly,
            count,
            depth: usize::MAX,
            budget_desc: None,
        },
    )
    .expect("budget");
    report
        .rows
        .iter()
        .map(|row| {
            let goals = row
                .cells
                .iter()
                .map(|cell| {
                    cell.goal.as_ref().map_or_else(
                        || "-".to_string(),
                        |goal| {
                            let parts: Vec<String> = goal
                                .iter()
                                .filter(|(_, quantity)| !quantity.is_zero())
                                .map(|(commodity, quantity)| {
                                    format!(
                                        "{}{}",
                                        commodity.as_str(),
                                        number(quantity.normalized())
                                    )
                                })
                                .collect();
                            if parts.is_empty() {
                                "0".to_string()
                            } else {
                                parts.join("+")
                            }
                        },
                    )
                })
                .collect();
            (row.account.clone(), goals)
        })
        .collect()
}

fn row(account: &str, goals: &[&str]) -> (String, Vec<String>) {
    (
        account.to_string(),
        goals.iter().map(|goal| (*goal).to_string()).collect(),
    )
}

/// hledger computes a budget assignment from the goal transactions ALONE,
/// not the actuals: `bal -M --budget -b 2026-01 -e 2026-04` budgets `assets:a`
/// at $-30 a month (January's $200 opening debt is not a goal) and
/// `liabilities:card` at 0.
#[test]
fn budget_assignments_read_the_goals_alone() {
    let j = journal(&format!(
        "{OPEN}
~ monthly from 2026-01-05  spend
    expenses:food   $30
    liabilities:card

~ every 20th day  pay
    assets:a
    liabilities:card          = $0
"
    ));
    let goals = budget_goals(&j, "2026-03-31", 3);
    assert!(
        goals.contains(&row("assets:a", &["$-30", "$-30", "$-30"])),
        "{goals:?}"
    );
    assert!(
        goals.contains(&row("liabilities:card", &["0", "0", "0"])),
        "{goals:?}"
    );
    assert!(
        goals.contains(&row("expenses:food", &["$30", "$30", "$30"])),
        "{goals:?}"
    );
}

/// hledger generates the goals from the journal's first transaction when the
/// report starts later, so February's payment sees January 25th's goal: with
/// the opening transaction the February goal is $-30, without it 0
/// (`bal -M --budget -b 2026-02 -e 2026-05`, `budget span` in `--debug=3`).
#[test]
fn budget_assignments_start_at_the_journals_first_date() {
    let rules = "
~ monthly from 2026-01-25  spend
    expenses:food   $30
    liabilities:card

~ every 20th day  pay
    assets:a
    liabilities:card          = $0
";
    let with_history = journal(&format!("{OPEN}{rules}"));
    let goals = budget_goals(&with_history, "2026-04-30", 3);
    assert!(
        goals.contains(&row("assets:a", &["$-30", "$-30", "$-30"])),
        "{goals:?}"
    );

    let rules_only = journal(rules);
    let goals = budget_goals(&rules_only, "2026-04-30", 3);
    assert!(
        goals.contains(&row("assets:a", &["0", "$-30", "$-30"])),
        "{goals:?}"
    );
    assert!(
        goals.contains(&row("liabilities:card", &["$-30", "0", "0"])),
        "{goals:?}"
    );
}

// ---------------------------------------------------------------------------
// The editor
// ---------------------------------------------------------------------------

/// The transaction as the editor's client sends it back: every leg the file
/// writes blank goes back blank (plan 32 D35), its assertion kept.
fn as_sent(txn: &Transaction) -> Transaction {
    let mut sent = txn.clone();
    for posting in &mut sent.postings {
        if posting.elided {
            posting.amounts.clear();
        }
        posting.elided = false;
    }
    sent
}

/// Re-saving an assigned transaction keeps it an assignment (never the
/// computed amount frozen into the file), and a new one can be added.
#[test]
fn the_editor_keeps_an_assignment_written_as_one() {
    let text = format!("{OPEN}\n2026-01-20 pay\n    assets:a\n    liabilities:card  = $0\n");
    let mut editor = JournalEditor::from_text("mem.journal", &text).expect("opens");
    let pay = editor.journal().transactions[1].clone();
    let mut renamed = as_sent(&pay);
    renamed.description = "pay the card".to_string();
    editor
        .replace_transaction(pay.index, &renamed)
        .expect("an assigned transaction re-saves");
    let source = editor.transaction_source(pay.index).expect("still there");
    assert!(source.contains("pay the card"), "{source}");
    assert!(source.contains("= $0"), "{source}");
    assert!(
        !source.contains("200"),
        "the computed amount is not written: {source}"
    );
    assert_eq!(
        postings_of(editor.journal(), "pay the card"),
        ["assets:a $-200", "liabilities:card $200"]
    );

    // A second payment, written as an assignment beside an elided leg.
    let mut again = as_sent(&pay);
    again.date = "2026-02-20".to_string();
    again.description = "pay again".to_string();
    editor
        .add_transaction(&again, InsertPosition::Append)
        .expect("a new assignment adds");
    assert_eq!(
        postings_of(editor.journal(), "pay again"),
        ["assets:a 0", "liabilities:card 0"]
    );
}

// ---------------------------------------------------------------------------
// Projections
// ---------------------------------------------------------------------------

/// A scenario line is one account and one fixed amount, which an assignment
/// is not: a scenario file holding one is refused, never read without it (a
/// save would then drop it). Commented out, it is kept as a comment.
#[test]
fn a_scenario_file_with_an_assignment_rule_is_refused_not_rewritten() {
    use ledgeline_core::projections::serialize::{SerializeError, scenario_from_text};
    let declared = std::collections::BTreeMap::new();
    let refused = scenario_from_text(USER_RULE, "/tmp/plan.journal", "plan", &declared);
    assert!(
        matches!(&refused, Err(SerializeError::Unreadable(why)) if why.contains("balance assignment")),
        "{refused:?}"
    );

    let commented: String = USER_RULE
        .lines()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("; {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let scenario =
        scenario_from_text(&commented, "/tmp/plan.journal", "plan", &declared).expect("reads");
    assert!(scenario.lines.is_empty());
    assert_eq!(scenario.comments.len(), 1, "{:?}", scenario.comments);
}
