//! Plan 55 WP6: lot editing from a client that states every lot.
//!
//! - a lot the client sends back unchanged keeps the file's spelling;
//! - a lot the client adds or changes is written in the least syntax that
//!   holds it (D9), and an amountless leg beside it is written out;
//! - a lot the client removes stays removed (no restore, no refusal);
//! - a sale can name a specific lot;
//! - the "track lots" action writes the `lots:` tag on the commodity
//!   directive, and nothing else;
//! - a lot posting tells the editor what the file writes, even when lot
//!   tracking split a transfer's fee off it.
//!
//! Every journal here is invented.

use ledgeline_core::Dec;
use ledgeline_core::edit::{EditOp, InsertPosition, JournalEditor};
use ledgeline_core::lot_writer::{described_lot, settle_lots};
use ledgeline_core::model::{
    Amount, AmountStyle, Commodity, CommoditySide, Cost, CostKind, Lot, Tindex, Transaction,
};

const PATH: &str = "/tmp/wp6-edit-lots/main.journal";

fn editor(text: &str) -> JournalEditor {
    JournalEditor::from_text(PATH, text).expect("the journal parses")
}

fn txn(editor: &JournalEditor, index: u32) -> Transaction {
    editor
        .journal()
        .transactions
        .iter()
        .find(|t| t.index == Tindex(index))
        .cloned()
        .expect("the transaction exists")
}

/// `txn` as a client sends it back: elided legs blank, the rest as written.
fn as_sent(mut txn: Transaction) -> Transaction {
    for posting in &mut txn.postings {
        if posting.elided {
            posting.amounts.clear();
        }
    }
    txn
}

fn dollars(mantissa: i128, places: u32) -> Amount {
    Amount {
        commodity_as_written: None,
        commodity: Commodity::from("$"),
        quantity: Dec::new(mantissa, places),
        style: AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: places,
        },
        cost: None,
        lot: None,
    }
}

/// A lot as the client describes one.
fn lot(date: Option<&str>, label: Option<&str>, cost: Option<Amount>, units: &Amount) -> Lot {
    described_lot(
        date.map(str::to_string),
        label.map(str::to_string),
        cost.map(|cost| (CostKind::Unit, cost)),
        units,
    )
    .expect("a valid lot")
}

fn replace_with_lots(editor: &mut JournalEditor, index: u32, body: Transaction) -> String {
    editor
        .replace_transaction_with_lots(Tindex(index), &body)
        .expect("the replace succeeds");
    editor.text()
}

const BOOK: &str = "\
account equity:opening  ; type: E
account revenues:gain  ; type: G
commodity AAPL  ; lots: FIFO

2026-01-01 Opening balances
    assets:broker      10 AAPL @ $50.00
    equity:opening

2026-01-10 Ledger forms, in Ledger's order
    assets:broker      2 AAPL [2026-01-08] {$60} (lot two)
    assets:cash        $-120

2026-03-01 Sell
    assets:broker      -4 AAPL @ $70
    assets:cash        $280
";

#[test]
fn an_unchanged_lot_keeps_the_files_spelling() {
    let mut editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 2));
    body.description = "Bought, Ledger style".to_string();
    let text = replace_with_lots(&mut editor, 2, body);
    assert!(
        text.contains("2 AAPL [2026-01-08] {$60} (lot two)"),
        "the Ledger-notation lot is untouched:\n{text}"
    );
}

#[test]
fn a_lot_added_to_an_opening_balance_moves_to_the_richer_syntax() {
    let mut editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 1));
    let units = body.postings[0].amounts[0].clone();
    body.postings[0].amounts[0].lot = Some(Box::new(lot(
        Some("2024-03-01"),
        Some("first"),
        Some(dollars(5000, 2)),
        &units,
    )));
    let text = replace_with_lots(&mut editor, 1, body);
    assert!(
        text.contains("10 AAPL {2024-03-01, \"first\", $50.00}"),
        "dated, labelled lot written without a redundant @:\n{text}"
    );
    assert!(
        text.contains("$-500.00"),
        "the balancing leg is written out:\n{text}"
    );
    assert!(
        !text.contains("{2024-03-01, \"first\", $50.00} @"),
        "{text}"
    );
}

#[test]
fn a_lot_that_says_nothing_new_stays_a_plain_price_under_a_tag() {
    let mut editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 1));
    body.postings[0].amounts[0].quantity = Dec::new(12, 0);
    let units = body.postings[0].amounts[0].clone();
    // Dated on the entry's own date: hledger's default, so not written.
    body.postings[0].amounts[0].lot = Some(Box::new(lot(
        Some("2026-01-01"),
        None,
        Some(dollars(5000, 2)),
        &units,
    )));
    let text = replace_with_lots(&mut editor, 1, body);
    assert!(text.contains("12 AAPL @ $50.00"), "{text}");
    assert!(!text.contains("12 AAPL {"), "{text}");
}

#[test]
fn a_removed_lot_stays_removed() {
    let mut editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 2));
    for amount in &mut body.postings[0].amounts {
        amount.lot = None;
        amount.cost = Some(Box::new(Cost {
            kind: CostKind::Unit,
            amount: dollars(60, 0),
        }));
    }
    let text = replace_with_lots(&mut editor, 2, body);
    assert!(text.contains("2 AAPL @ $60"), "{text}");
    assert!(!text.contains("(lot two)"), "{text}");
}

#[test]
fn a_sale_can_name_its_lot() {
    let mut editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 3));
    let units = body.postings[0].amounts[0].clone();
    body.postings[0].amounts[0].lot = Some(Box::new(lot(
        Some("2026-01-08"),
        Some("lot two"),
        Some(dollars(60, 0)),
        &units,
    )));
    let text = replace_with_lots(&mut editor, 3, body);
    assert!(
        text.contains("-4 AAPL {2026-01-08, \"lot two\", $60} @ $70"),
        "{text}"
    );
}

#[test]
fn a_batch_replace_with_lots_settles_them_too() {
    let mut editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 1));
    let units = body.postings[0].amounts[0].clone();
    body.postings[0].amounts[0].lot = Some(Box::new(lot(
        Some("2024-03-01"),
        None,
        Some(dollars(5000, 2)),
        &units,
    )));
    let fingerprint = editor
        .transaction_fingerprint(Tindex(1))
        .expect("fingerprint");
    editor
        .apply_batch(&[(
            Tindex(1),
            fingerprint,
            vec![EditOp::ReplaceWithLots(Box::new(body))],
        )])
        .expect("the batch applies");
    let text = editor.text();
    assert!(text.contains("10 AAPL {2024-03-01, $50.00}"), "{text}");
    assert!(text.contains("$-500.00"), "{text}");
}

#[test]
fn an_added_entry_with_a_lot_is_settled_before_it_is_written() {
    let mut editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 1));
    body.date = "2026-04-01".to_string();
    let units = body.postings[0].amounts[0].clone();
    body.postings[0].amounts[0].lot = Some(Box::new(lot(
        Some("2025-12-01"),
        None,
        Some(dollars(5000, 2)),
        &units,
    )));
    let settled = settle_lots(editor.journal(), None, &body)
        .expect("settled")
        .into_owned();
    editor
        .add_transaction(&settled, InsertPosition::Append)
        .expect("added");
    assert!(editor.text().contains("10 AAPL {2025-12-01, $50.00}"));
}

#[test]
fn a_buy_whose_lot_cost_and_price_disagree_is_refused() {
    let editor = editor(BOOK);
    let mut body = as_sent(txn(&editor, 1));
    let units = body.postings[0].amounts[0].clone();
    body.postings[0].amounts[0].lot = Some(Box::new(lot(
        Some("2024-03-01"),
        None,
        Some(dollars(4000, 2)),
        &units,
    )));
    assert!(settle_lots(editor.journal(), None, &body).is_err());
}

// ---------------------------------------------------------------------------
// Track lots
// ---------------------------------------------------------------------------

const PLAIN: &str = "\
commodity VTI  ; sector: funds

2026-01-01 Buy
    assets:broker      10 VTI @ $200
    assets:cash        $-2000

2026-01-02 Buy
    assets:broker      5 BND @ $70
    assets:cash        $-350
";

fn tracked(editor: &JournalEditor, symbol: &str) -> Option<&'static str> {
    ledgeline_core::lots::tracked_commodities(editor.journal())
        .into_iter()
        .find(|(commodity, _)| commodity.as_str() == symbol)
        .map(|(_, method)| method)
}

#[test]
fn track_lots_tags_an_existing_directive() {
    let mut editor = editor(PLAIN);
    let vti = Commodity::from("VTI");
    assert!(
        editor
            .set_commodity_lots(&vti, Some("fifo"))
            .expect("tagged")
    );
    assert!(
        editor
            .text()
            .contains("commodity VTI  ; sector: funds, lots: FIFO")
    );
    assert_eq!(tracked(&editor, "VTI"), Some("FIFO"));
    // Same method again: nothing to do.
    assert!(!editor.set_commodity_lots(&vti, Some("FIFO")).expect("same"));
    assert!(
        editor
            .set_commodity_lots(&vti, Some("HIFO"))
            .expect("changed")
    );
    assert_eq!(tracked(&editor, "VTI"), Some("HIFO"));
    assert!(editor.set_commodity_lots(&vti, None).expect("removed"));
    assert!(editor.text().contains("commodity VTI  ; sector: funds\n"));
    assert_eq!(tracked(&editor, "VTI"), None);
    // The entries are untouched throughout.
    assert!(
        editor
            .text()
            .contains("    assets:broker      10 VTI @ $200\n")
    );
}

#[test]
fn track_lots_declares_a_commodity_with_no_directive() {
    let mut editor = editor(PLAIN);
    let bnd = Commodity::from("BND");
    assert!(
        editor
            .set_commodity_lots(&bnd, Some("AVERAGE"))
            .expect("declared")
    );
    assert!(editor.text().ends_with("commodity BND  ; lots: AVERAGE\n"));
    assert_eq!(tracked(&editor, "BND"), Some("AVERAGE"));
    assert!(editor.set_commodity_lots(&bnd, Some("NOPE")).is_err());
    assert!(
        !editor
            .set_commodity_lots(&Commodity::from("XYZ"), None)
            .expect("nothing to remove")
    );
}

// ---------------------------------------------------------------------------
// What the file writes, under lot tracking
// ---------------------------------------------------------------------------

#[test]
fn a_transfer_with_its_fee_split_off_remembers_the_written_quantity() {
    let text = "\
commodity BTC  ; lots: FIFO

2026-01-01 Buy
    assets:wallet1     2 BTC @ $100
    assets:cash        $-200

2026-02-01 Move, paying a fee in kind
    assets:wallet1    -2 BTC
    assets:wallet2     1.9 BTC
    expenses:fees      0.1 BTC
";
    let journal = ledgeline_core::parse::parse_journal(text, "fee.journal").expect("parses");
    let served = ledgeline_core::lots::apply_journal(&journal);
    let moved = &served.transactions[1];
    let wallet1: Vec<_> = moved
        .postings
        .iter()
        .filter(|p| p.account.as_str() == "assets:wallet1")
        .collect();
    assert_eq!(
        wallet1.len(),
        2,
        "the fee was split off: {:#?}",
        moved.postings
    );
    let written: Vec<_> = wallet1.iter().filter(|p| p.generated.is_none()).collect();
    assert_eq!(written.len(), 1);
    let lot = written[0].lot.as_deref().expect("a lot posting");
    assert_eq!(written[0].amounts[0].quantity, Dec::new(-19, 1));
    assert_eq!(lot.written.len(), 1);
    assert_eq!(lot.written[0].quantity, Dec::new(-2, 0));
    let generated = wallet1
        .iter()
        .find(|p| p.generated.is_some())
        .expect("the fee part");
    assert!(
        generated
            .lot
            .as_deref()
            .is_some_and(|lot| lot.written.is_empty())
    );
}
