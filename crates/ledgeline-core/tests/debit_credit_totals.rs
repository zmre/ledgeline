//! The journal footer's debit and credit totals
//! ([`ledgeline_core::view::series::debit_credit_totals`]): the selected
//! accounts' postings at cost, per commodity, rounded per amount like the xlsx
//! export.

use ledgeline_core::journal_meta::report_styles;
use ledgeline_core::view::filter::JournalFilter;
use ledgeline_core::view::series::debit_credit_totals;
use ledgeline_core::{Journal, parse_journal};
use serde_json::{Value, json};

const JOURNAL: &str = "\
commodity $1,000.00

2026-01-01 opening
    assets:bank            $1,000.00
    equity:opening

2026-01-05 invoice
    assets:receivable        $250.00
    income:consulting

2026-01-10 shares at a unit cost
    assets:brokerage       3 ACME @ $10.333
    assets:bank

2026-01-12 euros at a total cost
    assets:bank           50.00 EUR @@ $55.00
    assets:bank             $-55.00

2026-01-15 a virtual adjustment
    (assets:receivable)        $1.00
";

fn parse() -> Journal {
    parse_journal(JOURNAL, "inline.journal").expect("parses")
}

fn totals(journal: &Journal, accounts: &[&str]) -> Value {
    let filter = JournalFilter::new(
        None,
        None,
        accounts.iter().map(|account| (*account).to_string()),
        "",
        "2026-01-01",
    )
    .expect("a filter with no search");
    let positions: Vec<u32> =
        (0..u32::try_from(journal.transactions.len()).expect("small")).collect();
    let totals = debit_credit_totals(journal, &positions, &filter, &report_styles(journal));
    // Just the figures, as `commodity: [debit, credit]`.
    let mut out = serde_json::Map::new();
    for entry in serde_json::to_value(totals)
        .expect("serializes")
        .as_array()
        .expect("array")
    {
        let figure = |key: &str| {
            let qty = &entry[key];
            format!("{}e-{}", qty["m"].as_str().expect("mantissa"), qty["p"])
        };
        out.insert(
            entry["commodity"].as_str().expect("commodity").to_string(),
            json!([figure("debit"), figure("credit")]),
        );
    }
    Value::Object(out)
}

#[test]
fn unfiltered_totals_balance_at_cost() {
    // The share purchase counts at its cost, rounded to the cent: 3 × $10.333
    // = $30.999 → $31.00, on both sides. The EUR leg counts as its $55.00.
    // The virtual $1.00 has no other side, so debits exceed credits by it.
    assert_eq!(
        totals(&parse(), &[]),
        json!({"$": ["133700e-2", "133600e-2"]})
    );
}

#[test]
fn a_selection_counts_only_its_accounts_postings() {
    let journal = parse();
    assert_eq!(
        totals(&journal, &["assets:receivable"]),
        json!({"$": ["25100e-2", "0e-0"]})
    );
    assert_eq!(
        totals(&journal, &["income"]),
        json!({"$": ["0e-0", "25000e-2"]})
    );
}

#[test]
fn an_empty_view_has_no_totals() {
    let journal = parse();
    let filter = JournalFilter::new(None, None, Vec::<String>::new(), "", "2026-01-01")
        .expect("a filter with no search");
    assert!(debit_credit_totals(&journal, &[], &filter, &report_styles(&journal)).is_empty());
}
