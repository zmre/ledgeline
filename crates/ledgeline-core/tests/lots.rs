//! hledger 2 lot tracking as Ledgeline serves it: the
//! processed journal's roles, fragments and generated legs, the per-lot
//! holdings read off them, and how the rest of the engine sees them. Parity
//! with hledger itself is `tests/lots_corpus.rs`'s; every expectation here
//! was checked against hledger 2.0 too.

use ledgeline_core::Dec;
use ledgeline_core::holdings::{HoldingsScope, ReturnIncome, ScopeMode, compute_holdings};
use ledgeline_core::lots::{self, holdings::held_lots, holdings::realised_gains};
use ledgeline_core::model::{FindingKind, Generated, Journal, LotRole};
use ledgeline_core::{parse_journal, wire};
use std::collections::BTreeSet;

/// Three AAPL lots bought at $50, $60, $70; FIFO sells 15.
const FIFO: &str = "commodity AAPL  ; lots:

2026-01-10 buy
    assets:broker    10 AAPL @ $50
    assets:cash

2026-02-10 buy
    assets:broker    10 AAPL @ $60
    assets:cash

2026-03-10 buy
    assets:broker    10 AAPL @ $70
    assets:cash

2026-04-10 sell
    assets:broker   -15 AAPL @ $80
    assets:cash      $1200

P 2026-05-01 AAPL $90
";

/// Every diagnostic, as the wire serves them.
fn diagnostics(journal: &Journal) -> Vec<serde_json::Value> {
    serde_json::to_value(wire::journal_to_all_diagnostics(journal))
        .ok()
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
}

fn served(text: &str) -> Journal {
    lots::apply_journal(&parse_journal(text, "lots.journal").expect("parses"))
}

#[test]
fn a_fifo_sale_takes_the_oldest_lots_and_infers_the_gain() {
    let journal = served(FIFO);
    let sale = &journal.transactions[3];
    let dispose = &sale.postings[0];
    let lot = dispose.lot.as_deref().expect("classified");
    assert_eq!(lot.role, LotRole::Dispose);
    let fragments: Vec<(&str, Dec)> = lot
        .fragments
        .iter()
        .map(|f| (f.account.as_str(), f.amount.quantity))
        .collect();
    assert_eq!(
        fragments,
        [
            ("assets:broker:{2026-01-10, $50}", Dec::new(-10, 0)),
            ("assets:broker:{2026-02-10, $60}", Dec::new(-5, 0)),
        ]
    );
    // 10 × $30 + 5 × $20 realised: hledger's `revenues:gain  $-400`.
    let gain = sale.postings.last().expect("a gain leg");
    assert_eq!(gain.account.0, "revenues:gain");
    assert_eq!(gain.amounts[0].quantity, Dec::new(-400, 0));
    assert!(matches!(gain.generated.as_deref(), Some(Generated::Lots)));
    assert_eq!(gain.lot.as_deref().map(|lot| lot.role), Some(LotRole::Gain));
    assert!(journal.findings.is_empty(), "{:?}", journal.findings);
}

#[test]
fn the_wire_marks_lot_roles_and_the_generated_leg_as_hledger_does() {
    let value = wire::journal_to_value(&served(FIFO)).expect("serializes");
    let sale = &value[3]["tpostings"];
    assert_eq!(
        sale[0]["ptags"][0],
        serde_json::json!(["_ptype", "dispose"])
    );
    assert_eq!(
        sale[2]["ptags"],
        serde_json::json!([["_generated-posting", ""], ["_ptype", "gain"]])
    );
    // The collapsed disposal shows the fields its two lots agree on: none.
    let basis = &sale[0]["pamount"][0]["acostbasis"];
    assert_eq!(basis["cbDate"], serde_json::Value::Null);
    assert_eq!(basis["cbCost"], serde_json::Value::Null);
}

#[test]
fn held_lots_and_realised_gains_follow_the_selected_lots() {
    let journal = served(FIFO);
    let held = held_lots(&journal, "2026-12-31").expect("no overflow");
    let rows: Vec<(&str, Dec, Dec, Option<Dec>)> = held
        .iter()
        .map(|lot| {
            (
                lot.lot_account.as_str(),
                lot.units,
                lot.cost,
                lot.realised.as_ref().map(|gain| gain.quantity),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "assets:broker:{2026-02-10, $60}",
                Dec::new(5, 0),
                Dec::new(300, 0),
                Some(Dec::new(100, 0))
            ),
            (
                "assets:broker:{2026-03-10, $70}",
                Dec::new(10, 0),
                Dec::new(700, 0),
                None
            ),
        ]
    );
    let realised = realised_gains(&journal.transactions, None, "2026-12-31").expect("ok");
    assert_eq!(realised.len(), 1);
    assert_eq!(realised[0].gain.quantity, Dec::new(400, 0));
    // Nothing realised before the sale.
    assert!(
        realised_gains(&journal.transactions, None, "2026-04-09")
            .expect("ok")
            .is_empty()
    );
}

#[test]
fn the_holdings_basis_is_the_lots_still_held() {
    let scope = HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include,
        as_of: "2026-06-01".to_string(),
        gain_since: None,
        value_in: None,
        selection: BTreeSet::new(),
        return_income: ReturnIncome::default(),
    };
    let holding = |journal: &Journal| {
        let report = compute_holdings(
            &journal.transactions,
            &journal.prices,
            &journal.accounts,
            &journal.commodity_tags,
            &scope,
        )
        .expect("report");
        report.holdings[0].clone()
    };
    // Average cost would leave 15 × $60 = $900; FIFO leaves $300 + $700.
    let lotted = holding(&served(FIFO));
    assert_eq!(lotted.basis, Some(Dec::new(1000, 0)));
    assert_eq!(lotted.market_value, Some(Dec::new(1350, 0)));
    assert_eq!(lotted.gain, Some(Dec::new(350, 0)));
    let pooled = holding(&parse_journal(FIFO, "lots.journal").expect("parses"));
    assert_eq!(pooled.basis, Some(Dec::new(900, 0)));
}

#[test]
fn a_balance_sheet_at_cost_balances_through_a_disposal() {
    use ledgeline_core::reports::{PostingFilter, account_totals};
    let journal = served(FIFO);
    let totals = account_totals(
        &journal.transactions,
        &PostingFilter {
            at_cost: true,
            ..PostingFilter::default()
        },
    )
    .expect("totals");
    let mut sum = Dec::zero();
    for amounts in totals.values() {
        for (commodity, quantity) in amounts.iter() {
            assert_eq!(commodity.0, "$", "everything values in dollars at cost");
            sum = sum.add(*quantity).expect("no overflow");
        }
    }
    assert!(
        sum.is_zero(),
        "at cost the journal nets to zero, got {sum:?}"
    );
}

#[test]
fn an_assert_rule_sees_the_inferred_gain() {
    let text = format!("{FIFO}\nassert none  revenues:gain balance:<-300\n");
    let diagnostics = diagnostics(&served(&text));
    let assert_rule = diagnostics
        .iter()
        .find(|d| d["rule"] == "assert-rule")
        .expect("the rule fails, as in hledger 2");
    let message = assert_rule["message"].as_str().unwrap_or_default();
    assert!(message.contains("revenues:gain  $-400"), "{message}");
}

#[test]
fn auto_rules_keep_the_gain_leg_and_never_fire_on_it() {
    let text = format!("{FIFO}\n= revenues\n    (budget:gains)  *1\n");
    let applied = ledgeline_core::auto::apply_journal(&served(&text));
    let sale = &applied.transactions[3];
    assert!(sale.postings.iter().any(|p| p.account.0 == "revenues:gain"));
    assert!(!sale.postings.iter().any(|p| p.account.0 == "budget:gains"));
    // Applying again changes nothing.
    assert_eq!(ledgeline_core::auto::apply_journal(&applied), applied);
}

#[test]
fn a_lot_error_is_a_finding_and_the_entry_is_served_as_written() {
    let text = "commodity XYZ  ; lots:

2025-01-10 buy
    assets:broker    5 XYZ @ $20
    assets:cash

2025-02-10 sell too many
    assets:broker   -8 XYZ @ $25
    assets:cash
";
    let journal = served(text);
    let finding = journal
        .findings
        .iter()
        .find(|f| f.kind == FindingKind::Lots)
        .expect("a lots finding");
    assert!(finding.message.starts_with(
        "Insufficient lots for commodity XYZ in account assets:broker: need 8 but only 5 available"
    ));
    assert_eq!(finding.transaction, Some(1));
    assert!(
        journal.transactions[1]
            .postings
            .iter()
            .all(|p| p.lot.is_none())
    );
    assert!(diagnostics(&journal).iter().any(|d| d["rule"] == "lots"));
}

#[test]
fn a_book_without_lots_is_shared_untouched() {
    let journal = std::sync::Arc::new(
        parse_journal(
            "2026-01-01 x\n    assets:cash  $5\n    income:salary\n",
            "plain.journal",
        )
        .expect("parses"),
    );
    assert!(!lots::uses_lots(&journal));
    assert!(std::sync::Arc::ptr_eq(
        &lots::apply_shared(&journal),
        &journal
    ));
}

/// Each thing that turns lot tracking on, alone: the cheap check that skips
/// building lot config must still see every one (hledger's
/// `journalHasLotFeatures`).
#[test]
fn every_lot_feature_alone_turns_lot_tracking_on() {
    let plain = "2026-01-10 buy\n    assets:broker    10 AAPL @ $50\n    assets:cash\n";
    for (why, prefix, body) in [
        ("commodity tag", "commodity AAPL  ; lots:\n\n", plain),
        (
            "commodity tag, any case",
            "commodity AAPL  ; LOTS: fifo\n\n",
            plain,
        ),
        (
            "account tag",
            "account assets:broker  ; lots: FIFO\n\n",
            plain,
        ),
        (
            "account tag on an unused account",
            "account assets:other  ; lots: NONE\n\n",
            plain,
        ),
        (
            "lot annotation",
            "",
            "2026-01-10 buy\n    assets:broker    10 AAPL {$50}\n    assets:cash  $-500\n",
        ),
        (
            "lot annotation in a periodic rule",
            "",
            "~ monthly\n    assets:broker    1 AAPL {$50}\n    assets:cash  $-50\n",
        ),
    ] {
        let journal = parse_journal(&format!("{prefix}{body}"), "lots.journal").expect("parses");
        assert!(lots::uses_lots(&journal), "{why}");
    }
    for (why, text) in [
        ("no lots", plain.to_string()),
        (
            "other tags only",
            format!("commodity AAPL  ; note: x\naccount assets:broker  ; type: A\n\n{plain}"),
        ),
    ] {
        let journal = std::sync::Arc::new(parse_journal(&text, "lots.journal").expect("parses"));
        assert!(!lots::uses_lots(&journal), "{why}");
        assert!(std::sync::Arc::ptr_eq(
            &lots::apply_shared(&journal),
            &journal
        ));
        assert_eq!(lots::apply_journal(&journal), *journal, "{why}");
    }
}

#[test]
fn an_assertion_on_a_multi_lot_sale_is_still_checked_and_stays_off_the_wire() {
    let text = FIFO.replace(
        "    assets:broker   -15 AAPL @ $80\n",
        "    assets:broker   -15 AAPL @ $80 = 16 AAPL\n",
    );
    let journal = served(&text);
    let failures =
        ledgeline_core::assertions::check_balance_assertions(&journal).expect("no overflow");
    assert_eq!(failures.len(), 1, "15 AAPL are left, not 16");
    let good = served(&FIFO.replace(
        "    assets:broker   -15 AAPL @ $80\n",
        "    assets:broker   -15 AAPL @ $80 = 15 AAPL\n",
    ));
    assert!(
        ledgeline_core::assertions::check_balance_assertions(&good)
            .expect("no overflow")
            .is_empty()
    );
    // hledger's JSON shows the sale's three postings, no carrier.
    let value = wire::journal_to_value(&good).expect("serializes");
    assert_eq!(value[3]["tpostings"].as_array().map(Vec::len), Some(3));
}

/// Selinger-style trading accounts: equity conversion postings record the
/// units at cost, and an explicit gain posting the difference. Checked
/// against hledger main (923c00eff), which accepts both entries. The gain
/// posting's account must be declared Gain: with conversion postings,
/// hledger recognises a gain posting by its account's type alone.
const TRADING: &str = "commodity $1,000.00
commodity FUND 1.000  ; lots:
account Assets  ; type:A
account Equity:Trading  ; type:V
account Income:Capital  ; type:G

2024-01-01 buy
    Assets:Broker:FUND          10 FUND @@ $1000.00
    Equity:Trading:USD-FUND    -10 FUND
    Equity:Trading:USD-FUND    $1000.00
    Assets:Cash               $-1000.00

2026-01-01 sell
    Assets:Cash                $1400.00
    Equity:Trading:USD-FUND   $SALE
    Equity:Trading:USD-FUND     10 FUND
    Assets:Broker:FUND         -10 FUND @@ $1400
    Income:Capital             $-400.00
";

fn lot_findings(journal: &Journal) -> Vec<String> {
    journal
        .findings
        .iter()
        .filter(|f| f.kind == FindingKind::Lots)
        .map(|f| f.message.clone())
        .collect()
}

#[test]
fn conversion_postings_at_cost_basis_balance_a_sale_with_no_basis_written() {
    let journal = served(&TRADING.replace("$SALE", "$-1000.00"));
    assert_eq!(lot_findings(&journal), Vec::<String>::new());
    let sale = &journal.transactions[1];
    let marks: Vec<(bool, bool)> = sale
        .postings
        .iter()
        .map(|p| (p.lot_marks.cost_posting, p.lot_marks.conversion_posting))
        .collect();
    assert_eq!(
        marks,
        [
            (false, false),
            (false, true),
            (false, true),
            (true, false),
            (false, false)
        ]
    );
    let dispose = sale.postings[3].lot.as_deref().expect("classified");
    assert_eq!(dispose.role, LotRole::Dispose);
    // The written gain is the gain: nothing generated.
    assert!(sale.postings.iter().all(|p| p.generated.is_none()));
}

#[test]
fn conversion_postings_at_the_sale_price_are_an_error() {
    let journal = served(
        &TRADING
            .replace("$SALE", "$-1400.00")
            .replace("    Income:Capital             $-400.00\n", ""),
    );
    assert_eq!(
        lot_findings(&journal),
        [
            "This disposal's equity conversion postings don't match its cost basis.\n\
          They should record the disposed units at their cost basis, $1,000.00,\n\
          but they record $1,400.00.\n\
          (Any difference from the sale price is the realised gain, which belongs in a gain \
          posting.)\n\nPostings were read as: unclassified, unclassified, unclassified, dispose."
        ]
    );
}

#[test]
fn an_unpriced_gift_is_disposed_of_at_cost_basis() {
    let journal = served(
        "commodity FUND  ; lots:

2024-01-01 buy
    assets:broker    10 FUND @ $100
    assets:cash

2024-02-01 buy
    assets:broker    10 FUND @ $120
    assets:cash

2026-01-01 gift
    assets:broker   -15 FUND
    expenses:gifts   15 FUND
",
    );
    assert_eq!(lot_findings(&journal), Vec::<String>::new());
    let gift = &journal.transactions[2];
    let receipt = gift.postings[1].amounts[0]
        .cost
        .as_deref()
        .expect("at cost");
    // 10 × $100 + 5 × $120, inferred: the file and the editor keep the entry
    // as written.
    assert_eq!(receipt.amount.quantity, Dec::new(1600, 0));
    assert!(receipt.inferred);
    assert!(gift.postings.iter().all(|p| p.lot_marks.atcost_disposal));
    // No gain: nothing generated.
    assert!(gift.postings.iter().all(|p| p.generated.is_none()));
}

#[test]
fn an_error_about_a_sale_from_several_lots_lists_its_posting_once() {
    let journal = served(
        "commodity VTI  ; lots:

2026-02-10 buy
    assets:brokerage    3 VTI @ $300
    assets:cash

2026-04-06 buy
    assets:brokerage    2 VTI @ $320
    assets:cash

2026-06-12 sell
    assets:cash         $1360
    assets:brokerage    -4 VTI @ $340
    revenues:gains      $0
",
    );
    let findings = lot_findings(&journal);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert!(
        findings[0].ends_with("Postings were read as: unclassified, dispose, gain."),
        "{}",
        findings[0]
    );
}
