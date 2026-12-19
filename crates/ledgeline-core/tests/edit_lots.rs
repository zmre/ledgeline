//! Lossless writers.
//!
//! - lots are written back exactly as they were read, in every notation, and a
//!   re-render of a lot entry is accepted only when it reads back as the same
//!   lot;
//! - a posting nobody changed keeps its original line (expressions, digit
//!   groups, Ledger lot order), even through a full replace;
//! - a client that sends a lot posting back without its lot (the edit wire has
//!   none yet) gets the lot restored, never silently turned into an `@`;
//! - the comment block directly above a transaction travels with it;
//! - a new lot entry writes its balancing leg.
//!
//! Every journal here is invented.

use ledgeline_core::edit::{EditError, EditOp, InsertPosition, JournalEditor, format_transaction};
use ledgeline_core::model::{Amount, Cost, CostKind, Posting, Tindex, Transaction};

const PATH: &str = "/tmp/edit-lots/main.journal";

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

/// `txn` as a caller that read it and sends it back would: every leg the file
/// leaves blank, blank again.
fn as_written(mut txn: Transaction) -> Transaction {
    for posting in &mut txn.postings {
        if posting.elided {
            posting.amounts.clear();
        }
    }
    txn
}

fn with_description(txn: Transaction, description: &str) -> Transaction {
    Transaction {
        description: description.to_string(),
        ..as_written(txn)
    }
}

const LOTS: &str = "\
2026-01-10 Buy dated and labelled
    assets:broker      10 AAPL {2026-01-09, \"L1\", $50.00}
    assets:cash        $-500.00

2026-01-11 Ledger forms, in Ledger's order
    assets:broker      2 AAPL [2026-01-08] {$60} (lot two)
    assets:cash        $-120

2026-01-12 Fixed and total
    assets:broker      10 AAPL {=$50}
    assets:broker      10 AAPL {{$500}}
    assets:cash        $-1000

2026-01-13 Subaccount
    assets:stocks:{2026-01-07, $40}   5 AAPL
    assets:cash                       $-200

2026-01-14 Grouped cost
    assets:broker      1 BRK {$1,000.00}
    assets:cash        $-1000.00

2026-03-01 Sell with the empty selector
    assets:broker      -5 AAPL {} @ $70
    assets:cash        $350
";

#[test]
fn a_rendered_lot_is_written_in_its_own_notation() {
    let editor = editor(LOTS);
    let rendered: Vec<String> = editor
        .journal()
        .transactions
        .iter()
        .map(|t| format_transaction(&as_written(t.clone())))
        .collect();
    let has = |at: usize, needle: &str| {
        assert!(
            rendered[at].contains(needle),
            "transaction {at} renders as\n{}\nwithout {needle:?}",
            rendered[at]
        );
    };
    has(0, "10 AAPL {2026-01-09, \"L1\", $50.00}");
    has(1, "2 AAPL {$60} [2026-01-08] (lot two)");
    has(2, "10 AAPL {=$50}");
    has(2, "10 AAPL {{$500}}");
    has(3, "assets:stocks:{2026-01-07, $40}  5 AAPL");
    has(4, "1 BRK {$1,000.00}");
    has(5, "-5 AAPL {} @ $70");
}

#[test]
fn a_rendered_lot_reads_back_as_the_same_journal() {
    let original = editor(LOTS);
    let rerendered: String = original
        .journal()
        .transactions
        .iter()
        .map(|t| format_transaction(&as_written(t.clone())))
        .collect::<Vec<_>>()
        .join("\n");
    let reread = editor(&rerendered);
    for (was, now) in original
        .journal()
        .transactions
        .iter()
        .zip(&reread.journal().transactions)
    {
        for (a, b) in was.postings.iter().zip(&now.postings) {
            assert_eq!(a.account, b.account, "{}", was.description);
            assert_eq!(a.amounts, b.amounts, "{}", was.description);
        }
    }
}

#[test]
fn a_full_replace_keeps_every_unchanged_posting_line() {
    let mut editor = editor(LOTS);
    for index in 1..=6 {
        let renamed = with_description(txn(&editor, index), &format!("renamed {index}"));
        editor
            .replace_transaction(Tindex(index), &renamed)
            .unwrap_or_else(|e| panic!("transaction {index}: {e}"));
    }
    let mut expected = LOTS.to_string();
    for (from, to) in [
        ("Buy dated and labelled", "renamed 1"),
        ("Ledger forms, in Ledger's order", "renamed 2"),
        ("Fixed and total", "renamed 3"),
        ("Subaccount", "renamed 4"),
        ("Grouped cost", "renamed 5"),
        ("Sell with the empty selector", "renamed 6"),
    ] {
        expected = expected.replace(from, to);
    }
    assert_eq!(editor.text(), expected);
}

#[test]
fn a_changed_lot_posting_is_rendered_with_its_lot() {
    let mut editor = editor(LOTS);
    let mut buy = as_written(txn(&editor, 1));
    buy.postings[0].amounts[0].quantity = ledgeline_core::Dec::new(12, 0);
    buy.postings[1].amounts[0].quantity = ledgeline_core::Dec::new(-60000, 2);
    editor
        .replace_transaction(Tindex(1), &buy)
        .expect("the lot is written, so the re-render is accepted");
    let text = editor.text();
    assert!(
        text.contains("assets:broker  12 AAPL {2026-01-09, \"L1\", $50.00}"),
        "{text}"
    );
    assert!(text.contains("assets:cash    $-600.00"), "{text}");
}

/// What the edit popup sends today: the posting without its lot, and the cost
/// hledger 2 derives from the lot (`acost`) as an `@`.
fn as_the_wire_sends_it(amount: &Amount) -> Amount {
    Amount {
        cost: amount.effective_cost().map(|cost| Box::new(cost.to_cost())),
        lot: None,
        ..amount.clone()
    }
}

#[test]
fn a_lot_the_client_dropped_is_restored_not_turned_into_a_price() {
    let mut editor = editor(LOTS);
    let mut buy = as_written(txn(&editor, 1));
    buy.postings[0].amounts = vec![as_the_wire_sends_it(&buy.postings[0].amounts[0])];
    buy.postings[0].amounts[0].quantity = ledgeline_core::Dec::new(12, 0);
    buy.postings[1].amounts[0].quantity = ledgeline_core::Dec::new(-60000, 2);
    editor
        .replace_transaction(Tindex(1), &buy)
        .expect("restored");
    let text = editor.text();
    assert!(
        text.contains("12 AAPL {2026-01-09, \"L1\", $50.00}\n"),
        "the lot comes back and the derived `@` goes:\n{text}"
    );

    // A price the file wrote itself stays.
    let mut sale = as_written(txn(&editor, 6));
    sale.postings[0].amounts = vec![as_the_wire_sends_it(&sale.postings[0].amounts[0])];
    sale.postings[1].amounts[0].quantity = ledgeline_core::Dec::new(351, 0);
    sale.postings[0].amounts[0].cost = Some(Box::new(Cost {
        kind: CostKind::Unit,
        amount: Amount {
            quantity: ledgeline_core::Dec::new(7020, 2),
            ..sale.postings[0].amounts[0]
                .cost
                .as_ref()
                .unwrap()
                .amount
                .clone()
        },
        inferred: false,
    }));
    editor
        .replace_transaction(Tindex(6), &sale)
        .expect("restored");
    assert!(
        editor.text().contains("-5 AAPL {} @ $70.20"),
        "{}",
        editor.text()
    );
}

#[test]
fn an_edit_that_would_drop_a_lot_is_refused() {
    let mut editor = editor(LOTS);
    let before = editor.text();
    // A posting added, so positions no longer pair up and nothing is restored.
    let mut buy = as_written(txn(&editor, 1));
    let plain = Amount {
        lot: None,
        cost: Some(Box::new(Cost {
            kind: CostKind::Unit,
            amount: buy.postings[1].amounts[0].clone(),
            inferred: false,
        })),
        ..buy.postings[0].amounts[0].clone()
    };
    let mut extra: Posting = buy.postings[1].clone();
    extra.account.0 = "expenses:fees".into();
    extra.amounts[0].quantity = ledgeline_core::Dec::new(0, 2);
    buy.postings[0].amounts = vec![Amount {
        cost: Some(Box::new(Cost {
            kind: CostKind::Unit,
            amount: Amount {
                quantity: ledgeline_core::Dec::new(5000, 2),
                ..plain.cost.as_ref().unwrap().amount.clone()
            },
            inferred: false,
        })),
        ..plain
    }];
    buy.postings.push(extra);
    let refused = editor
        .replace_transaction(Tindex(1), &buy)
        .expect_err("the lot would be lost");
    assert!(
        matches!(&refused, EditError::Unsupported(why) if why.contains("lot")),
        "{refused:?}"
    );
    assert_eq!(editor.text(), before, "nothing was written");
}

#[test]
fn replacing_postings_keeps_a_lot_too() {
    let mut editor = editor(LOTS);
    let buy = txn(&editor, 4);
    let mut with = buy.postings[0].clone();
    with.amounts = vec![as_the_wire_sends_it(&with.amounts[0])];
    with.account.0 = "assets:stocks".into();
    let ops = [EditOp::ReplacePostings {
        postings: vec![0],
        with: vec![with],
    }];
    let fingerprint = editor.transaction_fingerprint(Tindex(4)).expect("exists");
    editor
        .apply_batch(&[(Tindex(4), fingerprint, ops.to_vec())])
        .expect("the subaccount lot is restored");
    assert!(
        editor
            .text()
            .contains("assets:stocks:{2026-01-07, $40}  5 AAPL\n"),
        "{}",
        editor.text()
    );
}

const EXPRESSIONS: &str = "\
2026-03-09 dinner split three ways
    liabilities:card         $-107.00
    assets:receivable:ana    ($92.00 + $15.00) / 3
    assets:receivable:raj    ($92.00 + $15.00) / 3
    expenses:food

2026-03-10 groups
    assets:eur      1_000.00 EUR
    equity:eur     -1_000.00 EUR
";

#[test]
fn an_unchanged_expression_keeps_its_text() {
    let mut editor = editor(EXPRESSIONS);
    let renamed = with_description(txn(&editor, 1), "dinner, split");
    editor
        .replace_transaction(Tindex(1), &renamed)
        .expect("replaced");
    let grouped = with_description(txn(&editor, 2), "grouped");
    editor
        .replace_transaction(Tindex(2), &grouped)
        .expect("replaced");
    assert_eq!(
        editor.text(),
        EXPRESSIONS
            .replace("dinner split three ways", "dinner, split")
            .replace("10 groups", "10 grouped")
    );
}

#[test]
fn a_changed_expression_posting_is_written_as_its_new_value() {
    let mut editor = editor(EXPRESSIONS);
    let mut dinner = as_written(txn(&editor, 1));
    // Raj pays a dollar more; Ana's share is untouched.
    let raj = &mut dinner.postings[2].amounts[0];
    raj.quantity = raj.quantity.add(ledgeline_core::Dec::new(100, 2)).unwrap();
    dinner.postings[0].amounts[0].quantity = ledgeline_core::Dec::new(-10800, 2);
    editor
        .replace_transaction(Tindex(1), &dinner)
        .expect("replaced");
    let text = editor.text();
    assert!(
        text.contains("    assets:receivable:ana    ($92.00 + $15.00) / 3\n"),
        "{text}"
    );
    assert!(text.contains("assets:receivable:raj  $36.67\n"), "{text}");
}

// ---------------------------------------------------------------------------
// The comment block above a transaction belongs to it
// ---------------------------------------------------------------------------

const COMMENTED: &str = "\
; My books
2026-01-01 opening
    assets:cash    $100
    equity:opening

* January
; paid late
# by cheque
2026-01-02 rent
    expenses:rent  $50
    assets:cash
    ; posting note, belongs to assets:cash
; about the groceries
2026-01-03 groceries
    expenses:food  $20
    assets:cash

2026-01-04 last
    expenses:food  $5
    assets:cash
";

#[test]
fn a_delete_takes_the_comment_block_above_with_it() {
    let mut editor = editor(COMMENTED);
    editor.delete_transaction(Tindex(2)).expect("deleted");
    assert_eq!(
        editor.text(),
        COMMENTED.replace(
            "; paid late\n# by cheque\n2026-01-02 rent\n    expenses:rent  $50\n    assets:cash\n    ; posting note, belongs to assets:cash\n",
            ""
        ),
        "the notes go, the org heading stays"
    );
}

#[test]
fn a_delete_leaves_the_previous_postings_comment_and_the_preamble() {
    let mut editor = editor(COMMENTED);
    editor.delete_transaction(Tindex(3)).expect("deleted");
    assert_eq!(
        editor.text(),
        COMMENTED.replace(
            "; about the groceries\n2026-01-03 groceries\n    expenses:food  $20\n    assets:cash\n\n",
            ""
        )
    );
    editor.delete_transaction(Tindex(1)).expect("deleted");
    assert!(
        editor.text().starts_with("; My books\n* January\n"),
        "the file's preamble is not the first transaction's to take:\n{}",
        editor.text()
    );
}

#[test]
fn a_date_ordered_insert_never_splits_a_block_from_its_transaction() {
    let mut editor = editor(COMMENTED);
    let mut new = as_written(txn(&editor, 4));
    new.date = "2026-01-02".into();
    new.description = "coffee".into();
    editor
        .add_transaction(&new, InsertPosition::DateOrdered)
        .expect("added");
    let text = editor.text();
    assert!(
        text.contains(
            "    ; posting note, belongs to assets:cash\n\n2026-01-02 coffee\n    expenses:food  $5\n    assets:cash\n; about the groceries\n2026-01-03 groceries"
        ),
        "after rent's posting note, and still above the groceries' own note:\n{text}"
    );

    // Before everything: below the file's preamble, which is not the first
    // transaction's note.
    new.date = "2025-12-31".into();
    editor
        .add_transaction(&new, InsertPosition::DateOrdered)
        .expect("added");
    assert!(
        editor
            .text()
            .starts_with("; My books\n2025-12-31 coffee\n    expenses:food  $5\n    assets:cash\n\n2026-01-01 opening\n"),
        "{}",
        editor.text()
    );
}

#[test]
fn a_sort_carries_the_block_but_not_a_heading_or_the_preamble() {
    let text = "\
; My books
2026-02-01 later
    a  1
    b

* Section
; note on the early one
2026-01-01 early
    a  1
    b
";
    let plan = ledgeline_core::sort::plan(text).expect("plans");
    let sorted = ledgeline_core::sort::apply(text, &plan).expect("applies");
    assert_eq!(
        sorted,
        "\
; My books
; note on the early one
2026-01-01 early
    a  1
    b

* Section
2026-02-01 later
    a  1
    b
"
    );
}

// ---------------------------------------------------------------------------
// A new lot entry writes its balancing leg
// ---------------------------------------------------------------------------

#[test]
fn an_added_lot_entry_writes_its_balancing_leg() {
    let mut editor = editor(LOTS);
    let mut opening = as_written(txn(&editor, 1));
    opening.date = "2026-01-20".into();
    opening.description = "opening".into();
    opening.postings[1].account.0 = "equity:opening".into();
    opening.postings[1].amounts.clear();
    editor
        .add_transaction(&opening, InsertPosition::Append)
        .expect("added");
    assert!(
        editor
            .text()
            .ends_with("2026-01-20 opening\n    assets:broker   10 AAPL {2026-01-09, \"L1\", $50.00}\n    equity:opening  $-500.00\n"),
        "{}",
        editor.text()
    );
}

#[test]
fn a_lot_buy_with_its_cash_leg_written_balances() {
    let mut editor = editor(LOTS);
    let buy = as_written(txn(&editor, 3));
    editor
        .add_transaction(&buy, InsertPosition::Append)
        .expect("`{=$50}` and `{{$500}}` balance at their basis");
    let sale = as_written(txn(&editor, 6));
    editor
        .add_transaction(&sale, InsertPosition::Append)
        .expect("a sale balances at its price");
}
