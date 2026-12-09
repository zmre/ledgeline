//! Plan 55, the WP3/WP4 merge seam: a re-render writes an entry the way its
//! lines spell it.
//!
//! The model holds the names hledger reports — an account after the aliases
//! in force and the `apply account` parent, an amount in its canonical
//! commodity — and the parser records how each line wrote them
//! (`Posting::account_as_written`, `Transaction::account_prefix`,
//! `Amount::commodity_as_written`). Every writer path puts that spelling back
//! for an account or amount the edit left alone, writes a changed one as
//! given, and still refuses anything that would read back differently.
//!
//! Every journal here is invented.

use ledgeline_core::edit::{EditError, EditOp, JournalEditor};
use ledgeline_core::model::{AccountName, Posting, Tindex, Transaction};

const PATH: &str = "/tmp/seam-edit-spelling/main.journal";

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

/// `txn` as the edit wire sends it back: no spelling facts (the wire carries
/// none), and every leg the file leaves blank, blank again.
fn from_the_wire(mut txn: Transaction) -> Transaction {
    txn.account_prefix = None;
    for posting in &mut txn.postings {
        posting.account_as_written = None;
        if posting.elided {
            posting.amounts.clear();
        }
        for amount in &mut posting.amounts {
            amount.commodity_as_written = None;
            if let Some(cost) = amount.cost.as_deref_mut() {
                cost.amount.commodity_as_written = None;
            }
        }
        if let Some(assertion) = &mut posting.balance_assertion {
            assertion.amount.commodity_as_written = None;
        }
    }
    txn
}

/// A plain posting on `account`, as a client adds one: no amount.
fn blank_leg(account: &str) -> Posting {
    Posting {
        status: ledgeline_core::model::Status::Unmarked,
        ptype: ledgeline_core::model::PostingType::Regular,
        account: AccountName::from(account),
        account_as_written: None,
        amounts: Vec::new(),
        balance_assertion: None,
        date: None,
        date2: None,
        comment: String::new(),
        tags: Vec::new(),
        generated: None,
        elided: false,
        lot: None,
    }
}

fn apply(editor: &mut JournalEditor, index: u32, ops: Vec<EditOp>) -> Result<(), EditError> {
    let fingerprint = editor
        .transaction_fingerprint(Tindex(index))
        .expect("exists");
    editor.apply_batch(&[(Tindex(index), fingerprint, ops)])
}

fn assert_has(editor: &JournalEditor, needle: &str) {
    let text = editor.text();
    assert!(text.contains(needle), "expected {needle:?} in:\n{text}");
}

fn assert_lacks(editor: &JournalEditor, needle: &str) {
    let text = editor.text();
    assert!(!text.contains(needle), "unexpected {needle:?} in:\n{text}");
}

const ALIASED: &str = "\
alias checking = assets:bank:checking
alias assets:bank:old = assets:bank:main

2026-01-02 groceries
    expenses:food   $5.00
    checking       $-5.00
";

#[test]
fn the_parser_records_the_account_as_written() {
    let editor = editor(ALIASED);
    let entry = txn(&editor, 1);
    assert_eq!(entry.account_prefix, None);
    assert_eq!(entry.postings[0].account_as_written, None);
    assert_eq!(entry.postings[1].account.as_str(), "assets:bank:checking");
    assert_eq!(
        entry.postings[1].account_as_written.as_deref(),
        Some("checking")
    );
}

#[test]
fn an_unchanged_aliased_posting_keeps_its_alias_when_re_rendered() {
    let editor = editor(ALIASED);
    let rendered = editor
        .render_transaction(Tindex(1))
        .expect("renders")
        .expect("exists");
    assert!(
        rendered.contains("    checking       $-5.00\n"),
        "{rendered}"
    );
    assert!(!rendered.contains("assets:bank:checking"), "{rendered}");
}

#[test]
fn a_full_replace_that_renders_every_posting_keeps_the_alias() {
    // A third posting changes the count, so nothing is kept verbatim: every
    // line is rendered, and the unchanged one is still spelled `checking`.
    let mut editor = editor(ALIASED);
    let mut body = from_the_wire(txn(&editor, 1));
    body.postings[1].amounts.clear();
    body.postings.push(blank_leg("expenses:tips"));
    body.postings[2].amounts = body.postings[0].amounts.clone();
    body.postings[0].amounts[0].quantity = ledgeline_core::decimal::Dec::new(300, 2);
    body.postings[2].amounts[0].quantity = ledgeline_core::decimal::Dec::new(200, 2);
    editor
        .replace_transaction(Tindex(1), &body)
        .expect("the replace reads back");
    assert_has(&editor, "    checking\n");
    assert_has(&editor, "    expenses:tips  $2.00\n");
    assert_lacks(&editor, "    assets:bank:checking");
    assert_eq!(
        txn(&editor, 1).postings[1].account.as_str(),
        "assets:bank:checking"
    );
}

#[test]
fn replacing_an_aliased_posting_on_the_same_account_keeps_the_alias() {
    let mut editor = editor(ALIASED);
    let entry = from_the_wire(txn(&editor, 1));
    let mut with = entry.postings[1].clone();
    with.amounts[0].quantity = ledgeline_core::decimal::Dec::new(-500, 2);
    with.comment = "paid\n".to_string();
    apply(
        &mut editor,
        1,
        vec![EditOp::ReplacePostings {
            postings: vec![1],
            with: vec![with],
        }],
    )
    .expect("the replacement reads back");
    assert_has(&editor, "    checking  $-5.00  ; paid\n");
    assert_lacks(&editor, "    assets:bank:checking");
}

#[test]
fn a_posting_moved_to_a_new_account_writes_the_name_as_given() {
    let mut editor = editor(ALIASED);
    apply(
        &mut editor,
        1,
        vec![EditOp::SetPostingAccount {
            posting: 1,
            account: "assets:bank:savings".to_string(),
        }],
    )
    .expect("the new account reads back");
    assert_has(&editor, "    assets:bank:savings       $-5.00\n");

    // Moved onto an account the entry already writes under an alias: that
    // line's spelling, which reads back as the same account.
    let mut editor = self::editor(ALIASED);
    editor
        .set_posting_account(Tindex(1), 0, "assets:bank:checking")
        .expect("the alias reads back as the account");
    assert_has(&editor, "    checking   $5.00\n");
    assert_eq!(
        txn(&editor, 1).postings[0].account.as_str(),
        "assets:bank:checking"
    );
}

#[test]
fn a_new_name_that_an_alias_would_rewrite_is_refused() {
    // `assets:bank:old` is itself an alias source: written as given, it would
    // read back as `assets:bank:main`. The round-trip guard refuses it, on
    // every path, and nothing is written.
    let mut editor = editor(ALIASED);
    let before = editor.text();

    let refused = apply(
        &mut editor,
        1,
        vec![EditOp::SetPostingAccount {
            posting: 0,
            account: "assets:bank:old".to_string(),
        }],
    );
    assert!(refused.is_err(), "{refused:?}");

    let refused = editor.set_posting_account(Tindex(1), 0, "assets:bank:old");
    assert!(
        matches!(refused, Err(EditError::RoundTripMismatch(_))),
        "{refused:?}"
    );

    let mut body = from_the_wire(txn(&editor, 1));
    body.postings[0].account = AccountName::from("assets:bank:old");
    let refused = editor.replace_transaction(Tindex(1), &body);
    assert!(
        matches!(refused, Err(EditError::RoundTripMismatch(_))),
        "{refused:?}"
    );
    assert_eq!(editor.text(), before, "nothing was written");
}

const SCOPED_ALIAS: &str = "\
apply account home
alias food = groceries

2026-01-02 market
    food    $5.00
    cash
end aliases
end apply account
";

#[test]
fn an_alias_inside_apply_account_is_written_without_the_parent_or_the_target() {
    let editor = editor(SCOPED_ALIAS);
    let entry = txn(&editor, 1);
    assert_eq!(entry.account_prefix.as_deref(), Some("home"));
    assert_eq!(entry.postings[0].account.as_str(), "home:groceries");
    assert_eq!(
        entry.postings[0].account_as_written.as_deref(),
        Some("food")
    );
    assert_eq!(entry.postings[1].account.as_str(), "home:cash");
    assert_eq!(
        entry.postings[1].account_as_written.as_deref(),
        Some("cash")
    );

    let rendered = editor
        .render_transaction(Tindex(1))
        .expect("renders")
        .expect("exists");
    assert!(rendered.contains("    food  $5.00\n"), "{rendered}");
    assert!(rendered.contains("    cash\n"), "{rendered}");
    assert!(!rendered.contains("home:"), "{rendered}");
}

#[test]
fn editing_inside_apply_account_with_an_alias() {
    let mut editor = editor(SCOPED_ALIAS);
    let mut body = from_the_wire(txn(&editor, 1));
    body.description = "farmers market".to_string();
    body.postings.push(blank_leg("home:tips"));
    body.postings[2].amounts = body.postings[0].amounts.clone();
    body.postings[1].amounts = Vec::new();
    body.postings[0].amounts[0].quantity = ledgeline_core::decimal::Dec::new(400, 2);
    body.postings[2].amounts[0].quantity = ledgeline_core::decimal::Dec::new(100, 2);
    editor
        .replace_transaction(Tindex(1), &body)
        .expect("the replace reads back");
    assert_has(&editor, "    food  $4.00\n");
    assert_has(&editor, "    cash\n");
    assert_has(&editor, "    tips  $1.00\n");
    assert_lacks(&editor, "home:");
    assert_lacks(&editor, "groceries\n    ");
    let entry = txn(&editor, 1);
    assert_eq!(entry.postings[0].account.as_str(), "home:groceries");
    assert_eq!(entry.postings[2].account.as_str(), "home:tips");

    // Outside the parent no line in the block can name it.
    let mut body = from_the_wire(txn(&editor, 1));
    body.postings[2].account = AccountName::from("work:tips");
    let refused = editor.replace_transaction(Tindex(1), &body);
    assert!(
        matches!(&refused, Err(EditError::Unsupported(why)) if why.contains("apply account home")),
        "{refused:?}"
    );
}

const SCOPED: &str = "\
apply account home

2026-01-02 rent
    rent     $900.00
    bank
end apply account
";

#[test]
fn apply_account_with_no_alias_writes_every_path_without_the_parent() {
    let mut editor = editor(SCOPED);
    let entry = txn(&editor, 1);
    assert_eq!(entry.account_prefix.as_deref(), Some("home"));
    assert_eq!(
        entry.postings[0].account_as_written.as_deref(),
        Some("rent")
    );

    editor
        .set_posting_account(Tindex(1), 0, "home:housing")
        .expect("the server's account edit reads back");
    assert_has(&editor, "    housing     $900.00\n");

    apply(
        &mut editor,
        1,
        vec![EditOp::SetPostingAccount {
            posting: 0,
            account: "home:rent".to_string(),
        }],
    )
    .expect("the batch's account edit reads back");
    assert_has(&editor, "    rent     $900.00\n");

    let mut with = from_the_wire(txn(&editor, 1)).postings[1].clone();
    with.amounts = txn(&editor, 1).postings[1].amounts.clone();
    apply(
        &mut editor,
        1,
        vec![EditOp::ReplacePostings {
            postings: vec![1],
            with: vec![with],
        }],
    )
    .expect("the written leg reads back");
    assert_has(&editor, "    bank  $-900.00\n");
    assert_lacks(&editor, "home:");
    assert_eq!(txn(&editor, 1).postings[1].account.as_str(), "home:bank");
}

const COMMODITY_ALIAS: &str = "\
commodity USD 1,000.00  ; alias: $
commodity 1.00 hrs  ; alias: 60 min

2026-01-02 lunch
    expenses:food     $12.50 @ USD 1
    expenses:tips     USD 2.50
    assets:cash      $-15.00 = $85.00

2026-01-03 consulting
    (time:client)     30 min
";

#[test]
fn the_parser_records_a_plain_alias_symbol_but_not_a_unit_alias() {
    let editor = editor(COMMODITY_ALIAS);
    let lunch = txn(&editor, 1);
    let food = &lunch.postings[0].amounts[0];
    assert_eq!(food.commodity.as_str(), "USD");
    let written = food.commodity_as_written.as_deref().expect("written as $");
    assert_eq!(written.symbol.as_str(), "$");
    assert!(
        food.cost
            .as_ref()
            .unwrap()
            .amount
            .commodity_as_written
            .is_none(),
        "the cost was written canonically"
    );
    assert!(lunch.postings[1].amounts[0].commodity_as_written.is_none());
    let time = &txn(&editor, 2).postings[0].amounts[0];
    assert_eq!(time.commodity.as_str(), "hrs");
    assert!(
        time.commodity_as_written.is_none(),
        "a unit alias changed the quantity too, so its symbol is not kept"
    );
}

#[test]
fn a_re_render_keeps_each_commodity_spelling() {
    let editor = editor(COMMODITY_ALIAS);
    let rendered = editor
        .render_transaction(Tindex(1))
        .expect("renders")
        .expect("exists");
    assert!(rendered.contains("$12.50 @ USD 1"), "{rendered}");
    assert!(rendered.contains("USD 2.50"), "{rendered}");
    assert!(rendered.contains("$-15.00  = $85.00"), "{rendered}");

    // A unit alias is written in the canonical unit, which reads the same.
    let rendered = editor
        .render_transaction(Tindex(2))
        .expect("renders")
        .expect("exists");
    assert!(rendered.contains("0.5 hrs"), "{rendered}");
}

#[test]
fn an_edited_entry_keeps_its_commodity_alias() {
    let mut editor = editor(COMMODITY_ALIAS);
    let mut body = from_the_wire(txn(&editor, 1));
    // A new last leg: every posting is rendered, none kept verbatim.
    body.postings[2].amounts[0].quantity = ledgeline_core::decimal::Dec::new(-1400, 2);
    body.postings[2].balance_assertion = None;
    let mut extra = blank_leg("expenses:fees");
    extra.amounts = body.postings[1].amounts.clone();
    extra.amounts[0].quantity = ledgeline_core::decimal::Dec::new(-100, 2);
    body.postings.push(extra);
    editor
        .replace_transaction(Tindex(1), &body)
        .expect("the replace reads back");
    assert_has(&editor, "$12.50 @ USD 1");
    assert_has(&editor, "    expenses:tips  USD 2.50\n");
    assert_has(&editor, "    assets:cash    $-14.00\n");
    assert_has(&editor, "    expenses:fees  USD -1.00\n");
    let lunch = txn(&editor, 1);
    assert_eq!(lunch.postings[2].amounts[0].commodity.as_str(), "USD");
    assert_eq!(
        lunch.postings[2].amounts[0]
            .commodity_as_written
            .as_deref()
            .map(|w| w.symbol.as_str()),
        Some("$")
    );
}
