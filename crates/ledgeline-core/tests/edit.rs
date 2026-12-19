//! Integration, golden, and property tests for the journal write path
//! ([`ledgeline_core::edit`]).
//!
//! The property test is the key safety invariant: parse a journal, delete (or
//! append) a transaction, re-parse, and assert every *untouched* transaction's
//! source text is byte-identical to before — over a set of fixture journals and
//! every deletable position.

use ledgeline_core::decimal::Dec;
use ledgeline_core::edit::{EditError, InsertPosition, JournalEditor, format_transaction};
use ledgeline_core::model::{
    AccountName, Amount, AmountStyle, Commodity, CommoditySide, Cost, CostKind, Posting,
    PostingType, SourcePos, Status, Tindex, Transaction,
};
use proptest::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Builders + fixtures
// ---------------------------------------------------------------------------

fn dollar_style() -> AmountStyle {
    AmountStyle {
        side: CommoditySide::Left,
        spaced: false,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision: 2,
    }
}

fn dollars(mantissa: i128, places: u32) -> Amount {
    Amount {
        commodity_as_written: None,
        commodity: Commodity("$".into()),
        quantity: Dec::new(mantissa, places),
        style: dollar_style(),
        cost: None,
        lot: None,
    }
}

/// A regular posting; `amount` `None` means an elided (inferred) leg.
fn leg(account: &str, amount: Option<Amount>) -> Posting {
    Posting {
        account_as_written: None,
        status: Status::Unmarked,
        ptype: PostingType::Regular,
        account: AccountName(account.into()),
        amounts: amount.into_iter().collect(),
        balance_assertion: None,
        date: None,
        date2: None,
        comment: String::new(),
        tags: vec![],
        generated: None,
        elided: false,
        lot: None,
        lot_marks: ledgeline_core::model::LotMarks::default(),
    }
}

/// A cleared `$` transaction with the given legs.
fn cash_txn(date: &str, description: &str, postings: Vec<Posting>) -> Transaction {
    Transaction {
        account_prefix: None,
        index: Tindex(1),
        date: date.into(),
        date2: None,
        status: Status::Cleared,
        code: String::new(),
        description: description.into(),
        comment: String::new(),
        preceding_comment: String::new(),
        tags: vec![],
        postings,
        // The span is recomputed on reparse; a placeholder is fine for an input.
        source_span: (
            SourcePos { line: 1, column: 1 },
            SourcePos { line: 1, column: 1 },
        ),
        // The editor keys the added transaction by the file it lands in, not by
        // this placeholder; a fresh input carries no source file.
        source_file: PathBuf::new(),
    }
}

const THREE_TXNS: &str = "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-01-02 * B
    expenses:b  $2.00
    assets:bank

2024-01-03 * C
    expenses:c  $3.00
    assets:bank
";

const WITH_DIRECTIVES: &str = "\
; a small ledger
account assets:bank    ; type: A
commodity $1,000.00

2024-01-01 * Opening
    assets:bank  $100.00
    equity:opening

2024-01-15 * Coffee  ; treat: yes
    expenses:coffee  $4.50
    assets:bank
";

const TRAILING_COMMENT: &str = "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank
    ; a note trailing the postings

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
";

/// A ledger whose header and postings all carry same-line comments, so the
/// surgical edits can be checked for comment/whitespace preservation.
const WITH_COMMENTS: &str = "\
2024-01-01 * A  ; first txn
    expenses:a  $1.00  ; the expense
    assets:bank  ; from checking

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
";

fn sample_journal_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sample.journal");
    std::fs::read_to_string(path).expect("sample.journal readable")
}

/// Fixture journals used by the property tests, cached so the file is read once.
static FIXTURES: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
    vec![
        ("three".to_string(), THREE_TXNS.to_string()),
        ("directives".to_string(), WITH_DIRECTIVES.to_string()),
        ("trailing-comment".to_string(), TRAILING_COMMENT.to_string()),
        ("sample".to_string(), sample_journal_text()),
    ]
});

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Write `content` to a unique temp file and return its path.
fn write_temp(prefix: &str, content: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("ledgeline-edit-tests");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(format!("{prefix}-{}-{seq}.journal", std::process::id()));
    std::fs::write(&path, content).expect("write temp journal");
    path
}

/// The source text of every transaction, in file order.
fn ordered_sources(editor: &JournalEditor) -> Vec<String> {
    editor
        .journal()
        .transactions
        .iter()
        .map(|t| editor.transaction_source(t.index).expect("source"))
        .collect()
}

// ---------------------------------------------------------------------------
// Delete
// ---------------------------------------------------------------------------

#[test]
fn delete_middle_leaves_single_blank_and_identical_neighbors() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = ordered_sources(&editor);
    // Delete B (the 2nd transaction).
    editor.delete_transaction(Tindex(2)).unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-01-03 * C
    expenses:c  $3.00
    assets:bank
"
    );
    // A and C are byte-identical to before.
    let after = ordered_sources(&editor);
    assert_eq!(after, vec![before[0].clone(), before[2].clone()]);
}

#[test]
fn delete_first_transaction_keeps_directives_and_neighbor() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_DIRECTIVES).unwrap();
    let coffee_src = editor.transaction_source(Tindex(2)).unwrap();
    editor.delete_transaction(Tindex(1)).unwrap();
    let text = editor.text();
    // Directives survive; the Coffee txn is intact and byte-identical.
    assert!(text.starts_with("; a small ledger\naccount assets:bank"));
    assert!(text.contains("2024-01-15 * Coffee"));
    assert!(!text.contains("Opening"));
    assert_eq!(editor.transaction_source(Tindex(1)).unwrap(), coffee_src);
    assert_eq!(editor.transaction_count(), 1);
}

#[test]
fn delete_last_transaction() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    editor.delete_transaction(Tindex(3)).unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
    assert_eq!(editor.transaction_count(), 2);
}

#[test]
fn delete_consumes_trailing_in_transaction_comment() {
    let mut editor = JournalEditor::from_text("mem.journal", TRAILING_COMMENT).unwrap();
    let b_src = editor.transaction_source(Tindex(2)).unwrap();
    editor.delete_transaction(Tindex(1)).unwrap();
    // A's trailing "; a note" line goes with A; B remains byte-identical.
    assert_eq!(
        editor.text(),
        "\
2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
    assert_eq!(editor.transaction_source(Tindex(1)).unwrap(), b_src);
}

#[test]
fn delete_missing_transaction_errors_and_leaves_state() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = editor.text();
    let err = editor.delete_transaction(Tindex(99)).unwrap_err();
    assert!(matches!(err, EditError::TransactionNotFound(99)));
    assert_eq!(editor.text(), before);
    assert_eq!(editor.transaction_count(), 3);
}

// ---------------------------------------------------------------------------
// Add
// ---------------------------------------------------------------------------

#[test]
fn append_adds_txn_at_eof_with_one_blank() {
    let single = "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank
";
    let mut editor = JournalEditor::from_text("mem.journal", single).unwrap();
    let new_txn = cash_txn(
        "2024-02-01",
        "B",
        vec![
            leg("expenses:b", Some(dollars(200, 2))),
            leg("assets:bank", None),
        ],
    );
    editor
        .add_transaction(&new_txn, InsertPosition::Append)
        .unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-02-01 * B
    expenses:b  $2.00
    assets:bank
"
    );
    assert_eq!(editor.transaction_count(), 2);
}

#[test]
fn date_ordered_inserts_between_neighbors() {
    let two = "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-03-01 * C
    expenses:c  $3.00
    assets:bank
";
    let mut editor = JournalEditor::from_text("mem.journal", two).unwrap();
    let a_src = editor.transaction_source(Tindex(1)).unwrap();
    let c_src = editor.transaction_source(Tindex(2)).unwrap();
    let new_txn = cash_txn(
        "2024-02-01",
        "B",
        vec![
            leg("expenses:b", Some(dollars(200, 2))),
            leg("assets:bank", None),
        ],
    );
    editor
        .add_transaction(&new_txn, InsertPosition::DateOrdered)
        .unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-02-01 * B
    expenses:b  $2.00
    assets:bank

2024-03-01 * C
    expenses:c  $3.00
    assets:bank
"
    );
    // Neighbors byte-identical; B is spliced in between.
    assert_eq!(editor.transaction_source(Tindex(1)).unwrap(), a_src);
    assert_eq!(editor.transaction_source(Tindex(3)).unwrap(), c_src);
}

#[test]
fn add_unbalanced_transaction_is_rejected() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = editor.text();
    // Two explicit legs that do not sum to zero, no elided leg to absorb it.
    let bad = cash_txn(
        "2024-06-01",
        "bad",
        vec![
            leg("expenses:x", Some(dollars(500, 2))),
            leg("assets:bank", Some(dollars(-400, 2))),
        ],
    );
    let err = editor
        .add_transaction(&bad, InsertPosition::Append)
        .unwrap_err();
    assert!(matches!(err, EditError::Unbalanced(_)));
    assert_eq!(editor.text(), before);
    assert_eq!(editor.transaction_count(), 3);
}

#[test]
fn add_with_invalid_date_is_rejected_by_reparse_validate() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = editor.text();
    // Balances fine, but the date is not a valid calendar date, so the reparse
    // of the mutated text fails and the edit is refused.
    let bad = cash_txn(
        "2024-13-40",
        "bad date",
        vec![
            leg("expenses:x", Some(dollars(100, 2))),
            leg("assets:bank", None),
        ],
    );
    let err = editor
        .add_transaction(&bad, InsertPosition::Append)
        .unwrap_err();
    assert!(matches!(err, EditError::ParseInvalidAfterEdit(_)));
    assert_eq!(editor.text(), before);
}

#[test]
fn add_with_mismatched_decimal_mark_is_caught_by_round_trip_guard() {
    // The journal declares EUR with a comma decimal mark. If the caller builds a
    // EUR amount claiming a '.' mark, the formatted "1234.50 EUR" would re-parse
    // (using EUR's canonical ',') to 123450 — a silent 100x corruption. The
    // round-trip guard must catch it.
    let journal = "\
commodity 1.000,00 EUR

2024-01-01 * A
    expenses:a  10,00 EUR
    assets:wise
";
    let mut editor = JournalEditor::from_text("mem.journal", journal).unwrap();
    let before = editor.text();
    let wrong_style = AmountStyle {
        side: CommoditySide::Right,
        spaced: true,
        decimal_mark: Some('.'), // WRONG: EUR uses ','
        digit_groups: None,
        precision: 2,
    };
    let bad = Transaction {
        postings: vec![
            Posting {
                amounts: vec![Amount {
                    commodity_as_written: None,
                    commodity: Commodity("EUR".into()),
                    quantity: Dec::new(123_450, 2), // 1234.50
                    style: wrong_style,
                    cost: None,
                    lot: None,
                }],
                ..leg("expenses:travel", None)
            },
            leg("assets:wise", None),
        ],
        ..cash_txn("2024-02-01", "Hotel", vec![])
    };
    let err = editor
        .add_transaction(&bad, InsertPosition::Append)
        .unwrap_err();
    assert!(matches!(err, EditError::RoundTripMismatch(_)));
    assert_eq!(editor.text(), before);
}

#[test]
fn add_multi_commodity_posting_is_unsupported() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let mut posting = leg("assets:mixed", Some(dollars(100, 2)));
    posting.amounts.push(Amount {
        commodity_as_written: None,
        commodity: Commodity("EUR".into()),
        quantity: Dec::new(100, 2),
        style: dollar_style(),
        cost: None,
        lot: None,
    });
    let bad = cash_txn("2024-06-01", "mixed", vec![posting, leg("equity:x", None)]);
    let err = editor
        .add_transaction(&bad, InsertPosition::Append)
        .unwrap_err();
    assert!(matches!(err, EditError::Unsupported(_)));
}

#[test]
fn add_then_reparse_round_trips_a_cost_transaction() {
    // A buy with a unit cost appended to the sample journal balances and parses.
    let text = sample_journal_text();
    let mut editor = JournalEditor::from_text("sample.journal", &text).unwrap();
    let count = editor.transaction_count();
    let aapl_style = AmountStyle {
        side: CommoditySide::Right,
        spaced: true,
        decimal_mark: Some('.'),
        digit_groups: None,
        precision: 0,
    };
    let buy = cash_txn(
        "2026-07-15",
        "Fidelity | buy AAPL",
        vec![
            Posting {
                amounts: vec![Amount {
                    commodity_as_written: None,
                    commodity: Commodity("AAPL".into()),
                    quantity: Dec::new(2, 0),
                    style: aapl_style,
                    cost: Some(Box::new(Cost {
                        kind: CostKind::Unit,
                        amount: dollars(27000, 2),
                        inferred: false,
                    })),
                    lot: None,
                }],
                ..leg("assets:broker:taxable:aapl", None)
            },
            leg("assets:broker:taxable:cash", None),
        ],
    );
    editor
        .add_transaction(&buy, InsertPosition::Append)
        .unwrap();
    assert_eq!(editor.transaction_count(), count + 1);
    let added = editor.journal().transactions.last().unwrap();
    assert_eq!(added.description, "Fidelity | buy AAPL");
    assert_eq!(added.postings[0].amounts[0].quantity, Dec::new(2, 0));
    // The inferred cash leg is -$540.00.
    assert_eq!(added.postings[1].amounts[0].quantity, Dec::new(-54000, 2));
}

#[test]
fn dirty_files_lists_exactly_the_files_a_write_touched() {
    // Two real files on disk, one `include`ing the other, so `dirty_files` has
    // something to distinguish: an untouched main file that only `include`s,
    // and the year file a `DateOrdered` add actually lands in.
    let year = write_temp(
        "dirty-2025",
        "2025-06-01 * old\n    expenses:a  $1.00\n    assets:bank\n",
    );
    let year_name = year.file_name().unwrap().to_string_lossy().into_owned();
    let main = write_temp("dirty-main", &format!("include {year_name}\n"));

    let mut editor = JournalEditor::open(&main).unwrap();
    assert!(
        editor.dirty_files().is_empty(),
        "nothing is dirty before any edit"
    );

    let new_txn = cash_txn(
        "2025-06-15",
        "New",
        vec![
            leg("expenses:b", Some(dollars(500, 2))),
            leg("assets:bank", None),
        ],
    );
    editor
        .add_transaction(&new_txn, InsertPosition::DateOrdered)
        .unwrap();

    let dirty: Vec<PathBuf> = editor
        .dirty_files()
        .into_iter()
        .map(Path::to_path_buf)
        .collect();
    assert_eq!(
        dirty,
        vec![year.canonicalize().unwrap()],
        "only the year file the row landed in is dirty"
    );
    assert!(
        !dirty.contains(&main.canonicalize().unwrap()),
        "the main file only `include`s and was never touched"
    );

    editor.save().unwrap();
    assert!(
        editor.dirty_files().is_empty(),
        "save clears the dirty flag"
    );
}

// ---------------------------------------------------------------------------
// Surgical edits: set_description / set_posting_account
// ---------------------------------------------------------------------------

#[test]
fn set_description_rewrites_only_header_and_preserves_postings_and_comments() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    let b_src = editor.transaction_source(Tindex(2)).unwrap();

    editor.set_description(Tindex(1), "A renamed").unwrap();

    // Only the header's description changed; its comment and every posting line
    // (accounts, amounts, comments, whitespace) are byte-identical.
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A renamed  ; first txn
    expenses:a  $1.00  ; the expense
    assets:bank  ; from checking

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
    // Neighbor B is untouched.
    assert_eq!(editor.transaction_source(Tindex(2)).unwrap(), b_src);
    assert_eq!(editor.journal().transactions[0].description, "A renamed");
}

#[test]
fn set_description_rejects_semicolon_and_leaves_state() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    let before = editor.text();
    // A ';' would parse as a comment, so the description would not round-trip.
    let err = editor.set_description(Tindex(1), "A ; sneaky").unwrap_err();
    assert!(matches!(err, EditError::RoundTripMismatch(_)));
    assert_eq!(editor.text(), before);
}

/// A transaction whose header and posting comments both continue onto their
/// own indented lines — the model joins those lines with `\n`.
const MULTI_LINE_COMMENTS: &str = "\
2024-01-01 * A  ; first
    ; second: tag
    expenses:a  $1.00
    ; posting note
    assets:bank
";

#[test]
fn header_rewrite_keeps_a_multi_line_comment_on_its_own_lines() {
    let mut editor = JournalEditor::from_text("mem.journal", MULTI_LINE_COMMENTS).unwrap();
    editor.set_description(Tindex(1), "A renamed").unwrap();
    // Only the same-line part rides the rebuilt header; the continuation line is
    // already in the file below it and must not be pulled up or duplicated.
    assert_eq!(
        editor.text(),
        MULTI_LINE_COMMENTS.replace("* A ", "* A renamed ")
    );
}

#[test]
fn replace_writes_every_comment_line_as_an_indented_comment() {
    let mut editor = JournalEditor::from_text("mem.journal", MULTI_LINE_COMMENTS).unwrap();
    let mut txn = editor.journal().transactions[0].clone();
    // What a client sends back: the elided leg blank.
    txn.postings
        .iter_mut()
        .filter(|posting| posting.elided)
        .for_each(|posting| posting.amounts.clear());
    editor.replace_transaction(Tindex(1), &txn).unwrap();
    assert_eq!(editor.text(), MULTI_LINE_COMMENTS);

    // A comment carrying a directive stays a comment: no line reaches column 0.
    let mut hostile = txn;
    hostile.comment = "x\nalias /.*/=expenses:junk\n".to_string();
    hostile.postings[0].comment = "y\nP 2026-01-01 USD 1000 EUR\n".to_string();
    editor.replace_transaction(Tindex(1), &hostile).unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A  ; x
    ; alias /.*/=expenses:junk
    expenses:a  $1.00  ; y
    ; P 2026-01-01 USD 1000 EUR
    assets:bank
"
    );
    assert!(editor.journal().aliases.is_empty());
    assert!(editor.journal().prices.is_empty());
}

#[test]
fn set_status_rewrites_only_the_header_marker_and_preserves_the_rest() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    let b_src = editor.transaction_source(Tindex(2)).unwrap();

    // Cleared (`*`) -> Pending (`!`): only the marker char changes; the date, the
    // description, the header comment, and BOTH posting lines (accounts, amounts,
    // comments, whitespace) stay byte-identical.
    editor.set_status(Tindex(1), Status::Pending).unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 ! A  ; first txn
    expenses:a  $1.00  ; the expense
    assets:bank  ; from checking

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
    assert_eq!(editor.journal().transactions[0].status, Status::Pending);

    // Pending -> Unmarked drops the marker entirely (no dangling space before `A`).
    editor.set_status(Tindex(1), Status::Unmarked).unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 A  ; first txn
    expenses:a  $1.00  ; the expense
    assets:bank  ; from checking

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
    assert_eq!(editor.journal().transactions[0].status, Status::Unmarked);

    // Unmarked -> Cleared restores the original bytes exactly.
    editor.set_status(Tindex(1), Status::Cleared).unwrap();
    assert_eq!(editor.text(), WITH_COMMENTS);
    assert_eq!(editor.journal().transactions[0].status, Status::Cleared);

    // Neighbor B was byte-identical through every rewrite.
    assert_eq!(editor.transaction_source(Tindex(2)).unwrap(), b_src);
}

#[test]
fn set_status_unknown_transaction_is_transaction_not_found() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    let before = editor.text();
    let err = editor.set_status(Tindex(99), Status::Pending).unwrap_err();
    assert!(matches!(err, EditError::TransactionNotFound(99)));
    assert_eq!(editor.text(), before);
}

#[test]
fn set_posting_account_replaces_only_the_account_token() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    let b_src = editor.transaction_source(Tindex(2)).unwrap();

    editor
        .set_posting_account(Tindex(1), 0, "expenses:groceries")
        .unwrap();

    // Only "expenses:a" -> "expenses:groceries"; the amount, its 2-space gap, and
    // the trailing comment are all preserved byte-for-byte.
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A  ; first txn
    expenses:groceries  $1.00  ; the expense
    assets:bank  ; from checking

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
    assert_eq!(editor.transaction_source(Tindex(2)).unwrap(), b_src);
    assert_eq!(
        editor.journal().transactions[0].postings[0].account.0,
        "expenses:groceries"
    );
}

#[test]
fn set_posting_account_edits_the_elided_leg_only() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    // Posting 1 is the elided (amount-less) leg "assets:bank" with a comment.
    editor
        .set_posting_account(Tindex(1), 1, "assets:savings")
        .unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A  ; first txn
    expenses:a  $1.00  ; the expense
    assets:savings  ; from checking

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
}

#[test]
fn set_posting_account_out_of_range_is_posting_not_found() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    let before = editor.text();
    let err = editor
        .set_posting_account(Tindex(1), 9, "assets:x")
        .unwrap_err();
    assert!(matches!(
        err,
        EditError::PostingNotFound { txn: 1, posting: 9 }
    ));
    assert_eq!(editor.text(), before);
}

#[test]
fn set_posting_account_skips_interleaved_comment_line() {
    // A standalone comment line sits between the two postings; the second posting
    // must still be located positionally (comment lines are not postings).
    let journal = "\
2024-01-01 * A
    expenses:a  $1.00
    ; a note between postings
    assets:bank
";
    let mut editor = JournalEditor::from_text("mem.journal", journal).unwrap();
    editor
        .set_posting_account(Tindex(1), 1, "assets:savings")
        .unwrap();
    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A
    expenses:a  $1.00
    ; a note between postings
    assets:savings
"
    );
}

// ---------------------------------------------------------------------------
// Full replace: replace_transaction (in place, comment-preserving)
// ---------------------------------------------------------------------------

#[test]
fn replace_transaction_keeps_neighbors_byte_identical_and_preserves_comments() {
    let mut editor = JournalEditor::from_text("mem.journal", WITH_COMMENTS).unwrap();
    let b_src = editor.transaction_source(Tindex(2)).unwrap();

    // Rebuild A with a new description/amount but keep the header + posting
    // comments, so the full replace must round-trip them.
    let mut expense = leg("expenses:a", Some(dollars(150, 2)));
    expense.comment = "the expense\n".into();
    let mut cash = leg("assets:bank", None);
    cash.comment = "from checking\n".into();
    let mut replacement = cash_txn("2024-01-01", "A replaced", vec![expense, cash]);
    replacement.comment = "first txn\n".into();

    editor.replace_transaction(Tindex(1), &replacement).unwrap();

    assert_eq!(
        editor.text(),
        "\
2024-01-01 * A replaced  ; first txn
    expenses:a  $1.50  ; the expense
    assets:bank  ; from checking

2024-01-02 * B
    expenses:b  $2.00
    assets:bank
"
    );
    // Neighbor B is byte-identical.
    assert_eq!(editor.transaction_source(Tindex(2)).unwrap(), b_src);
    // The elided leg was filled in on reparse: -$1.50.
    assert_eq!(
        editor.journal().transactions[0].postings[1].amounts[0].quantity,
        Dec::new(-150, 2)
    );
}

#[test]
fn replace_transaction_unbalanced_is_rejected_and_leaves_state() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = editor.text();
    let bad = cash_txn(
        "2024-01-02",
        "bad",
        vec![
            leg("expenses:x", Some(dollars(500, 2))),
            leg("assets:bank", Some(dollars(-400, 2))),
        ],
    );
    let err = editor.replace_transaction(Tindex(2), &bad).unwrap_err();
    assert!(matches!(err, EditError::Unbalanced(_)));
    assert_eq!(editor.text(), before);
}

#[test]
fn replace_transaction_missing_index_is_not_found() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let ok = cash_txn(
        "2024-01-02",
        "x",
        vec![
            leg("expenses:x", Some(dollars(100, 2))),
            leg("assets:bank", None),
        ],
    );
    let err = editor.replace_transaction(Tindex(99), &ok).unwrap_err();
    assert!(matches!(err, EditError::TransactionNotFound(99)));
}

// ---------------------------------------------------------------------------
// Save / external-change guard / atomic write
// ---------------------------------------------------------------------------

#[test]
fn save_writes_atomically_and_round_trips() {
    let path = write_temp("save", THREE_TXNS);
    let mut editor = JournalEditor::open(&path).unwrap();
    editor.delete_transaction(Tindex(2)).unwrap();
    editor.save().unwrap();

    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert_eq!(on_disk, editor.text());
    // Re-open to confirm the saved file parses and reflects the delete.
    let reopened = JournalEditor::open(&path).unwrap();
    assert_eq!(reopened.transaction_count(), 2);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn save_refuses_when_file_changed_externally() {
    let path = write_temp("external", THREE_TXNS);
    let mut editor = JournalEditor::open(&path).unwrap();
    editor.delete_transaction(Tindex(2)).unwrap();

    // Simulate a concurrent external edit with DIFFERENT content.
    std::fs::write(&path, "2099-01-01 * external\n    a  $1\n    b\n").unwrap();
    let err = editor.save().unwrap_err();
    assert!(matches!(err, EditError::ExternalChange));

    // The external content is preserved — we did not clobber it.
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert!(on_disk.contains("external"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn save_allowed_after_content_preserving_touch() {
    let path = write_temp("touch", THREE_TXNS);
    let mut editor = JournalEditor::open(&path).unwrap();
    editor.delete_transaction(Tindex(1)).unwrap();

    // Rewrite the SAME bytes (mtime changes, content hash does not).
    std::fs::write(&path, THREE_TXNS).unwrap();
    // The content-hash guard confirms the file is unchanged, so save proceeds.
    editor.save().unwrap();
    let reopened = JournalEditor::open(&path).unwrap();
    assert_eq!(reopened.transaction_count(), 2);
    let _ = std::fs::remove_file(&path);
}

// ---------------------------------------------------------------------------
// Multi-file journals: editing a transaction that lives in an `include`d file
// touches ONLY that file, leaving the main journal + other includes identical.
// ---------------------------------------------------------------------------

/// A fresh temp dir holding a main journal that `include`s two others; returns
/// `(dir, main, sub, other)`. The three transactions get tindex 1 (main), 2
/// (sub), 3 (other) in file order. Each included transaction's `source_span` is
/// relative to its own file.
fn write_multifile() -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ledgeline-mf-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let main = dir.join("main.journal");
    let sub = dir.join("sub.journal");
    let other = dir.join("other.journal");
    std::fs::write(
        &main,
        "\
account assets:bank

2024-01-01 * Main
    expenses:main  $10.00
    assets:bank

include sub.journal
include other.journal
",
    )
    .expect("write main");
    std::fs::write(
        &sub,
        "\
2024-02-01 * Sub
    expenses:sub  $20.00
    assets:bank
",
    )
    .expect("write sub");
    std::fs::write(
        &other,
        "\
2024-03-01 * Other
    expenses:other  $30.00
    assets:bank
",
    )
    .expect("write other");
    (dir, main, sub, other)
}

/// Run `edit` against a multi-file journal opened at `main`, save, and assert the
/// main file and the `other` include are byte-identical to before while `sub`
/// (the edited include) now satisfies `sub_check`. Returns nothing; panics on a
/// broken invariant. Keeps every op's before/after boilerplate DRY.
fn edit_only_touches_sub(edit: impl FnOnce(&mut JournalEditor), sub_check: impl FnOnce(&str)) {
    let (dir, main, sub, other) = write_multifile();
    let main_before = std::fs::read_to_string(&main).unwrap();
    let other_before = std::fs::read_to_string(&other).unwrap();

    let mut editor = JournalEditor::open(&main).unwrap();
    assert_eq!(editor.transaction_count(), 3);
    edit(&mut editor);
    editor.save().unwrap();

    // Only sub.journal was written; main + other are byte-identical on disk.
    assert_eq!(
        std::fs::read_to_string(&main).unwrap(),
        main_before,
        "main.journal must be byte-identical"
    );
    assert_eq!(
        std::fs::read_to_string(&other).unwrap(),
        other_before,
        "other.journal must be byte-identical"
    );
    sub_check(&std::fs::read_to_string(&sub).unwrap());

    // The whole journal still reparses from disk.
    assert!(JournalEditor::open(&main).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_included_txn_writes_only_that_include() {
    edit_only_touches_sub(
        |editor| {
            editor.delete_transaction(Tindex(2)).unwrap();
            assert_eq!(editor.transaction_count(), 2);
        },
        |sub_after| {
            assert!(
                !sub_after.contains("Sub"),
                "sub still has txn:\n{sub_after}"
            )
        },
    );
}

#[test]
fn set_description_on_included_txn_writes_only_that_include() {
    edit_only_touches_sub(
        |editor| editor.set_description(Tindex(2), "Sub renamed").unwrap(),
        |sub_after| {
            assert_eq!(
                sub_after,
                "\
2024-02-01 * Sub renamed
    expenses:sub  $20.00
    assets:bank
"
            );
        },
    );
}

#[test]
fn set_posting_account_on_included_txn_writes_only_that_include() {
    edit_only_touches_sub(
        |editor| {
            editor
                .set_posting_account(Tindex(2), 0, "expenses:groceries")
                .unwrap();
        },
        |sub_after| {
            assert_eq!(
                sub_after,
                "\
2024-02-01 * Sub
    expenses:groceries  $20.00
    assets:bank
"
            );
        },
    );
}

#[test]
fn set_status_on_included_txn_writes_only_that_include() {
    edit_only_touches_sub(
        |editor| editor.set_status(Tindex(2), Status::Pending).unwrap(),
        |sub_after| {
            assert_eq!(
                sub_after,
                "\
2024-02-01 ! Sub
    expenses:sub  $20.00
    assets:bank
"
            );
        },
    );
}

#[test]
fn replace_included_txn_writes_only_that_include() {
    let mut expense = leg("expenses:sub", Some(dollars(2500, 2)));
    expense.comment = "bumped\n".into();
    let cash = leg("assets:bank", None);
    let replacement = {
        let mut t = cash_txn("2024-02-01", "Sub replaced", vec![expense, cash]);
        t.comment = "note\n".into();
        t
    };
    edit_only_touches_sub(
        move |editor| editor.replace_transaction(Tindex(2), &replacement).unwrap(),
        |sub_after| {
            assert_eq!(
                sub_after,
                "\
2024-02-01 * Sub replaced  ; note
    expenses:sub  $25.00  ; bumped
    assets:bank
"
            );
        },
    );
}

#[test]
fn included_external_change_is_refused_and_writes_nothing() {
    let (dir, main, sub, other) = write_multifile();
    let main_before = std::fs::read_to_string(&main).unwrap();
    let other_before = std::fs::read_to_string(&other).unwrap();

    let mut editor = JournalEditor::open(&main).unwrap();
    editor
        .set_posting_account(Tindex(2), 0, "expenses:renamed")
        .unwrap();

    // A concurrent external edit to the INCLUDED file with different content.
    let hijacked = "2099-09-09 * Hijack\n    a  $1\n    b\n";
    std::fs::write(&sub, hijacked).unwrap();

    let err = editor.save().unwrap_err();
    assert!(matches!(err, EditError::ExternalChange));

    // Nothing was written: sub keeps the external content, main + other untouched.
    assert_eq!(std::fs::read_to_string(&sub).unwrap(), hijacked);
    assert_eq!(std::fs::read_to_string(&main).unwrap(), main_before);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), other_before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unbalanced_replace_on_included_txn_leaves_all_files_unchanged() {
    let (dir, main, sub, other) = write_multifile();
    let main_before = std::fs::read_to_string(&main).unwrap();
    let sub_before = std::fs::read_to_string(&sub).unwrap();
    let other_before = std::fs::read_to_string(&other).unwrap();

    let mut editor = JournalEditor::open(&main).unwrap();
    let bad = cash_txn(
        "2024-02-01",
        "bad",
        vec![
            leg("expenses:x", Some(dollars(500, 2))),
            leg("assets:bank", Some(dollars(-400, 2))),
        ],
    );
    let err = editor.replace_transaction(Tindex(2), &bad).unwrap_err();
    assert!(matches!(err, EditError::Unbalanced(_)));
    // Rejected in memory; save writes nothing new (no dirty files).
    editor.save().unwrap();

    assert_eq!(std::fs::read_to_string(&main).unwrap(), main_before);
    assert_eq!(std::fs::read_to_string(&sub).unwrap(), sub_before);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), other_before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nested_include_edit_writes_only_the_deepest_file() {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ledgeline-nest-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.journal");
    let mid = dir.join("mid.journal");
    let deep = dir.join("deep.journal");
    std::fs::write(
        &main,
        "2024-01-01 * Main\n    expenses:m  $1.00\n    assets:bank\n\ninclude mid.journal\n",
    )
    .unwrap();
    std::fs::write(
        &mid,
        "2024-02-01 * Mid\n    expenses:mid  $2.00\n    assets:bank\n\ninclude deep.journal\n",
    )
    .unwrap();
    std::fs::write(
        &deep,
        "2024-03-01 * Deep\n    expenses:deep  $3.00\n    assets:bank\n",
    )
    .unwrap();
    let main_before = std::fs::read_to_string(&main).unwrap();
    let mid_before = std::fs::read_to_string(&mid).unwrap();

    let mut editor = JournalEditor::open(&main).unwrap();
    assert_eq!(editor.transaction_count(), 3);
    // The deep txn is tindex 3, two includes down.
    editor.set_description(Tindex(3), "Deep renamed").unwrap();
    editor.save().unwrap();

    assert_eq!(std::fs::read_to_string(&main).unwrap(), main_before);
    assert_eq!(std::fs::read_to_string(&mid).unwrap(), mid_before);
    assert_eq!(
        std::fs::read_to_string(&deep).unwrap(),
        "2024-03-01 * Deep renamed\n    expenses:deep  $3.00\n    assets:bank\n"
    );
    let reopened = JournalEditor::open(&main).unwrap();
    assert_eq!(reopened.transaction_count(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Date-ordered add across a per-year `include` split: the new transaction lands
// in the FILE that holds its date-neighbors, date-ordered within that file, and
// every other file stays byte-identical.
// ---------------------------------------------------------------------------

/// The four files of a per-year journal: `main` includes `2024`/`2025`/`2026`.
/// File order (tindex) is 2024a(1), 2024b(2), 2025a(3), 2025b(4), 2026a(5).
struct PerYear {
    dir: PathBuf,
    files: [PathBuf; 4],
}

const PY_MAIN: usize = 0;
const PY_2024: usize = 1;
const PY_2025: usize = 2;
const PY_2026: usize = 3;

fn read_file(path: &PathBuf) -> String {
    std::fs::read_to_string(path).expect("read journal file")
}

fn write_per_year() -> PerYear {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ledgeline-py-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    // On macOS $TMPDIR is /var/... (a symlink to /private/var/...); the parser stores
    // canonicalized `source_file` paths, so canonicalize the root here to match.
    let dir = dir.canonicalize().expect("canonicalize temp dir");
    let main = dir.join("main.journal");
    let y2024 = dir.join("2024.journal");
    let y2025 = dir.join("2025.journal");
    let y2026 = dir.join("2026.journal");
    std::fs::write(
        &main,
        "\
account assets:bank

include 2024.journal
include 2025.journal
include 2026.journal
",
    )
    .expect("write main");
    std::fs::write(
        &y2024,
        "\
2024-03-01 * Jan 2024
    expenses:a  $10.00
    assets:bank

2024-09-01 * Fall 2024
    expenses:b  $20.00
    assets:bank
",
    )
    .expect("write 2024");
    std::fs::write(
        &y2025,
        "\
2025-02-01 * Early 2025
    expenses:c  $30.00
    assets:bank

2025-11-01 * Late 2025
    expenses:d  $40.00
    assets:bank
",
    )
    .expect("write 2025");
    std::fs::write(
        &y2026,
        "\
2026-01-01 * Early 2026
    expenses:e  $50.00
    assets:bank
",
    )
    .expect("write 2026");
    PerYear {
        dir,
        files: [main, y2024, y2025, y2026],
    }
}

/// A fresh `$5.00 / assets:bank` cash transaction dated `date` (description
/// `"New"`), used to probe date-ordered placement.
fn new_cash(date: &str) -> Transaction {
    cash_txn(
        date,
        "New",
        vec![
            leg("expenses:new", Some(dollars(500, 2))),
            leg("assets:bank", None),
        ],
    )
}

/// Add `new_txn` DateOrdered to a fresh per-year journal and assert that exactly
/// the file at `changed_idx` becomes `expected` while the other three stay
/// byte-identical; then reopen and assert the added row is found IN the changed
/// file. Cleans up the temp dir.
fn assert_date_ordered_lands_in(new_txn: &Transaction, changed_idx: usize, expected: &str) {
    let py = write_per_year();
    let befores: Vec<String> = py.files.iter().map(read_file).collect();

    let mut editor = JournalEditor::open(&py.files[PY_MAIN]).unwrap();
    assert_eq!(editor.transaction_count(), 5);
    editor
        .add_transaction(new_txn, InsertPosition::DateOrdered)
        .unwrap();
    editor.save().unwrap();

    for (idx, path) in py.files.iter().enumerate() {
        let after = read_file(path);
        if idx == changed_idx {
            assert_eq!(after, expected, "unexpected content in {}", path.display());
        } else {
            assert_eq!(
                after,
                befores[idx],
                "{} must be byte-identical",
                path.display()
            );
        }
    }

    // The whole journal reparses, and the new row lives in the file it was written
    // to (its `source_file`), proving the added-txn location logic follows the file.
    let reopened = JournalEditor::open(&py.files[PY_MAIN]).unwrap();
    assert_eq!(reopened.transaction_count(), 6);
    let added = reopened
        .journal()
        .transactions
        .iter()
        .find(|t| t.description == new_txn.description && t.date == new_txn.date)
        .expect("added transaction present after reopen");
    assert_eq!(
        added.source_file, py.files[changed_idx],
        "added row must live in the changed file"
    );

    let _ = std::fs::remove_dir_all(&py.dir);
}

#[test]
fn date_ordered_add_lands_in_matching_year_file() {
    // 2025-06-15 falls between Early 2025 and Late 2025 → into 2025.journal.
    assert_date_ordered_lands_in(
        &new_cash("2025-06-15"),
        PY_2025,
        "\
2025-02-01 * Early 2025
    expenses:c  $30.00
    assets:bank

2025-06-15 * New
    expenses:new  $5.00
    assets:bank

2025-11-01 * Late 2025
    expenses:d  $40.00
    assets:bank
",
    );
}

#[test]
fn date_ordered_add_after_last_txn_of_a_middle_file_appends_to_that_file() {
    // 2025-12-15's predecessor is Late 2025 — the LAST txn in 2025.journal — so the
    // row appends at that file's EOF; 2026.journal is untouched.
    assert_date_ordered_lands_in(
        &new_cash("2025-12-15"),
        PY_2025,
        "\
2025-02-01 * Early 2025
    expenses:c  $30.00
    assets:bank

2025-11-01 * Late 2025
    expenses:d  $40.00
    assets:bank

2025-12-15 * New
    expenses:new  $5.00
    assets:bank
",
    );
}

#[test]
fn date_ordered_add_earlier_than_all_lands_before_earliest() {
    // 2023-06-01 precedes every transaction → before Jan 2024 in 2024.journal.
    assert_date_ordered_lands_in(
        &new_cash("2023-06-01"),
        PY_2024,
        "\
2023-06-01 * New
    expenses:new  $5.00
    assets:bank

2024-03-01 * Jan 2024
    expenses:a  $10.00
    assets:bank

2024-09-01 * Fall 2024
    expenses:b  $20.00
    assets:bank
",
    );
}

#[test]
fn date_ordered_add_later_than_all_lands_after_latest_in_latest_file() {
    // 2027-01-01 is later than everything → after Early 2026 in 2026.journal (the
    // latest file); no matching per-year file exists, which is acceptable.
    assert_date_ordered_lands_in(
        &new_cash("2027-01-01"),
        PY_2026,
        "\
2026-01-01 * Early 2026
    expenses:e  $50.00
    assets:bank

2027-01-01 * New
    expenses:new  $5.00
    assets:bank
",
    );
}

// ---------------------------------------------------------------------------
// Golden format_transaction
// ---------------------------------------------------------------------------

#[test]
fn golden_format_transaction_shapes() {
    // Multi-posting salary with a pending status, code, and comment.
    let salary = Transaction {
        status: Status::Pending,
        code: "PR-7".into(),
        comment: "payroll: acme\n".into(),
        ..cash_txn(
            "2026-07-27",
            "Acme Corp | July salary",
            vec![
                leg("income:salary", Some(dollars(-566_000, 2))),
                leg("expenses:taxes:federal", Some(dollars(115_000, 2))),
                leg("assets:bank:checking", None),
            ],
        )
    };
    // Amounts align on the widest account field ("expenses:taxes:federal", 22),
    // with a 2-space minimum gap; the elided leg is account-only.
    let expected = format!(
        "2026-07-27 ! (PR-7) Acme Corp | July salary  ; payroll: acme\n\
         {indent}income:salary{p1}$-5660.00\n\
         {indent}expenses:taxes:federal{p2}$1150.00\n\
         {indent}assets:bank:checking\n",
        indent = "    ",
        p1 = " ".repeat(22 - "income:salary".len() + 2),
        p2 = " ".repeat(2),
    );
    assert_eq!(format_transaction(&salary), expected);
}

// ---------------------------------------------------------------------------
// Property tests — the core safety invariant
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Deleting any single transaction leaves every other transaction's source
    /// text byte-identical, and reduces the count by exactly one.
    #[test]
    fn delete_keeps_other_transactions_byte_identical(
        fixture_idx in 0usize..FIXTURES.len(),
        seed in 0usize..1_000_000,
    ) {
        let (name, text) = &FIXTURES[fixture_idx];
        let mut editor = JournalEditor::from_text(format!("{name}.journal"), text).unwrap();
        let n = editor.transaction_count();
        prop_assume!(n > 0);
        let pos = seed % n;

        let before = ordered_sources(&editor);
        let target = editor.journal().transactions[pos].index;
        editor.delete_transaction(target).unwrap();

        prop_assert_eq!(editor.transaction_count(), n - 1);
        let after = ordered_sources(&editor);
        let mut expected = before.clone();
        expected.remove(pos);
        prop_assert_eq!(after, expected);
        // The mutated journal still re-parses (delete_transaction guarantees it).
        prop_assert!(JournalEditor::from_text("x.journal", &editor.text()).is_ok());
    }

    /// Appending a transaction leaves all existing transactions byte-identical
    /// (as the leading run) and increases the count by exactly one.
    #[test]
    fn append_keeps_existing_transactions_byte_identical(
        fixture_idx in 0usize..FIXTURES.len(),
        cents in 1i128..100_000,
    ) {
        let (name, text) = &FIXTURES[fixture_idx];
        let mut editor = JournalEditor::from_text(format!("{name}.journal"), text).unwrap();
        let n = editor.transaction_count();
        let before = ordered_sources(&editor);

        let new_txn = cash_txn(
            "2099-12-31",
            "proptest appended",
            vec![
                leg("expenses:test", Some(dollars(cents, 2))),
                leg("assets:bank", None),
            ],
        );
        editor.add_transaction(&new_txn, InsertPosition::Append).unwrap();

        prop_assert_eq!(editor.transaction_count(), n + 1);
        let after = ordered_sources(&editor);
        // Every original transaction is unchanged, in order, at the front.
        prop_assert_eq!(&after[..n], &before[..]);
        // The appended transaction is exactly the formatted text.
        prop_assert_eq!(&after[n], &format_transaction(&new_txn));
    }
}

// ---------------------------------------------------------------------------
// Bulk add (perf fix): `JournalEditor::add_transactions`.
//
// The core safety anchor is EQUIVALENCE: a bulk call must produce the same
// journal, byte for byte, as adding the same transactions one at a time via
// the existing (unchanged) `add_transaction`, in whatever order they were
// given — `InsertPosition::DateOrdered` always finds the chronologically
// correct spot regardless of call order, so both paths must converge on the
// identical, date-sorted result.
// ---------------------------------------------------------------------------

/// A cleared `$` cash transaction with one explicit leg (`amount`) and one
/// elided leg on `assets:bank`, for the bulk tests below.
fn bulk_cash(date: &str, description: &str, account: &str, cents: i128) -> Transaction {
    cash_txn(
        date,
        description,
        vec![
            leg(account, Some(dollars(cents, 2))),
            leg("assets:bank", None),
        ],
    )
}

#[test]
fn bulk_add_matches_sequential_add_in_the_same_gap_regardless_of_input_order() {
    let two = "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-05-01 * E
    expenses:e  $5.00
    assets:bank
";
    let b1 = bulk_cash("2024-02-01", "B1", "expenses:b1", 200);
    let b2 = bulk_cash("2024-03-01", "B2", "expenses:b2", 300);
    let b3 = bulk_cash("2024-04-01", "B3", "expenses:b3", 400);

    // Bulk: fed deliberately out of date order.
    let mut bulk_editor = JournalEditor::from_text("mem.journal", two).unwrap();
    bulk_editor
        .add_transactions(
            &[b3.clone(), b1.clone(), b2.clone()],
            InsertPosition::DateOrdered,
        )
        .unwrap();

    // Sequential: the SAME out-of-order input, one `add_transaction` call each.
    let mut seq_editor = JournalEditor::from_text("mem.journal", two).unwrap();
    for txn in [&b3, &b1, &b2] {
        seq_editor
            .add_transaction(txn, InsertPosition::DateOrdered)
            .unwrap();
    }

    assert_eq!(bulk_editor.text(), seq_editor.text());
    assert_eq!(
        bulk_editor.text(),
        "\
2024-01-01 * A
    expenses:a  $1.00
    assets:bank

2024-02-01 * B1
    expenses:b1  $2.00
    assets:bank

2024-03-01 * B2
    expenses:b2  $3.00
    assets:bank

2024-04-01 * B3
    expenses:b3  $4.00
    assets:bank

2024-05-01 * E
    expenses:e  $5.00
    assets:bank
"
    );
}

/// Exercises BOTH chaining shapes ([`InsertPosition::DateOrdered`]'s
/// `insert_before`, and the EOF/append shape) in the SAME bulk call: two new
/// transactions land before the only existing one, two land after it (at
/// EOF). Cross-checked against the same four transactions added one at a time
/// in the same (shuffled) order.
#[test]
fn bulk_add_handles_insert_before_and_append_style_groups_in_the_same_call() {
    let one = "\
2024-06-01 * M
    expenses:m  $1.00
    assets:bank
";
    let early1 = bulk_cash("2024-01-01", "Early1", "expenses:e1", 100);
    let early2 = bulk_cash("2024-02-01", "Early2", "expenses:e2", 200);
    let late1 = bulk_cash("2024-09-01", "Late1", "expenses:l1", 300);
    let late2 = bulk_cash("2024-10-01", "Late2", "expenses:l2", 400);
    let shuffled = [late2.clone(), early1.clone(), late1.clone(), early2.clone()];

    let mut editor = JournalEditor::from_text("mem.journal", one).unwrap();
    editor
        .add_transactions(&shuffled, InsertPosition::DateOrdered)
        .unwrap();

    let expected = "\
2024-01-01 * Early1
    expenses:e1  $1.00
    assets:bank

2024-02-01 * Early2
    expenses:e2  $2.00
    assets:bank

2024-06-01 * M
    expenses:m  $1.00
    assets:bank

2024-09-01 * Late1
    expenses:l1  $3.00
    assets:bank

2024-10-01 * Late2
    expenses:l2  $4.00
    assets:bank
";
    assert_eq!(editor.text(), expected);

    let mut seq_editor = JournalEditor::from_text("mem.journal", one).unwrap();
    for txn in &shuffled {
        seq_editor
            .add_transaction(txn, InsertPosition::DateOrdered)
            .unwrap();
    }
    assert_eq!(editor.text(), seq_editor.text());
}

/// Two new transactions land in DIFFERENT `include`d (per-year) files in ONE
/// bulk call: each lands in the file that holds its chronological neighbors,
/// `dirty_files()` lists exactly the two touched year files (not the main
/// file, not the untouched 2026 file), and every untouched file is
/// byte-identical on disk afterward.
#[test]
fn bulk_add_lands_across_different_year_files_in_one_call() {
    let py = write_per_year();
    let befores: Vec<String> = py.files.iter().map(read_file).collect();

    let new_2025 = bulk_cash("2025-06-15", "New1", "expenses:new1", 500);
    let new_2023 = bulk_cash("2023-06-01", "New2", "expenses:new2", 500);

    let mut editor = JournalEditor::open(&py.files[PY_MAIN]).unwrap();
    assert_eq!(editor.transaction_count(), 5);
    editor
        .add_transactions(&[new_2025, new_2023], InsertPosition::DateOrdered)
        .unwrap();
    assert_eq!(editor.transaction_count(), 7);

    let dirty: Vec<PathBuf> = editor
        .dirty_files()
        .into_iter()
        .map(Path::to_path_buf)
        .collect();
    assert_eq!(
        dirty.len(),
        2,
        "exactly the two files a new row actually landed in: {dirty:?}"
    );
    assert!(dirty.contains(&py.files[PY_2024]));
    assert!(dirty.contains(&py.files[PY_2025]));
    assert!(!dirty.contains(&py.files[PY_MAIN]));
    assert!(!dirty.contains(&py.files[PY_2026]));

    editor.save().unwrap();

    assert_eq!(
        read_file(&py.files[PY_2024]),
        "\
2023-06-01 * New2
    expenses:new2  $5.00
    assets:bank

2024-03-01 * Jan 2024
    expenses:a  $10.00
    assets:bank

2024-09-01 * Fall 2024
    expenses:b  $20.00
    assets:bank
"
    );
    assert_eq!(
        read_file(&py.files[PY_2025]),
        "\
2025-02-01 * Early 2025
    expenses:c  $30.00
    assets:bank

2025-06-15 * New1
    expenses:new1  $5.00
    assets:bank

2025-11-01 * Late 2025
    expenses:d  $40.00
    assets:bank
"
    );
    assert_eq!(read_file(&py.files[PY_MAIN]), befores[PY_MAIN]);
    assert_eq!(read_file(&py.files[PY_2026]), befores[PY_2026]);

    let _ = std::fs::remove_dir_all(&py.dir);
}

#[test]
fn bulk_add_unbalanced_member_anywhere_in_the_batch_rejects_the_whole_batch_and_writes_nothing() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = editor.text();

    let good1 = bulk_cash("2024-04-01", "good1", "expenses:g1", 100);
    // Two explicit legs that do not balance, no elided leg to absorb it.
    let bad = cash_txn(
        "2024-04-02",
        "bad",
        vec![
            leg("expenses:x", Some(dollars(500, 2))),
            leg("assets:bank", Some(dollars(-400, 2))),
        ],
    );
    let good2 = bulk_cash("2024-04-03", "good2", "expenses:g2", 200);

    let err = editor
        .add_transactions(&[good1, bad, good2], InsertPosition::Append)
        .unwrap_err();
    assert!(
        matches!(err, EditError::BulkTransaction { index: 1, .. }),
        "must name the SECOND (0-based index 1) transaction: {err}"
    );
    assert_eq!(
        editor.text(),
        before,
        "a rejected batch writes NOTHING, not even the good ones"
    );
    assert_eq!(editor.transaction_count(), 3);
}

#[test]
fn bulk_add_round_trip_mismatch_member_rejects_the_whole_batch_and_writes_nothing() {
    // The journal declares EUR with a comma decimal mark (mirrors
    // `add_with_mismatched_decimal_mark_is_caught_by_round_trip_guard`, the
    // singular-path version of this same guard).
    let journal = "\
commodity 1.000,00 EUR

2024-01-01 * A
    expenses:a  10,00 EUR
    assets:wise
";
    let mut editor = JournalEditor::from_text("mem.journal", journal).unwrap();
    let before = editor.text();

    let good = bulk_cash("2024-02-01", "Good", "expenses:g", 100);
    let wrong_style = AmountStyle {
        side: CommoditySide::Right,
        spaced: true,
        decimal_mark: Some('.'), // WRONG: EUR uses ','
        digit_groups: None,
        precision: 2,
    };
    let bad = Transaction {
        postings: vec![
            Posting {
                amounts: vec![Amount {
                    commodity_as_written: None,
                    commodity: Commodity("EUR".into()),
                    quantity: Dec::new(123_450, 2), // 1234.50
                    style: wrong_style,
                    cost: None,
                    lot: None,
                }],
                ..leg("expenses:travel", None)
            },
            leg("assets:wise", None),
        ],
        ..cash_txn("2024-02-02", "Hotel", vec![])
    };

    let err = editor
        .add_transactions(&[good, bad], InsertPosition::Append)
        .unwrap_err();
    assert!(
        matches!(err, EditError::BulkTransaction { index: 1, .. }),
        "must name the SECOND (0-based index 1) transaction: {err}"
    );
    assert_eq!(editor.text(), before);
}

/// A batch member with an uncheckable structural problem (an invalid calendar
/// date) fails the COMBINED reparse itself — a failure that cannot be pinned
/// on one input transaction — so it must NOT be reported as
/// [`EditError::BulkTransaction`], unlike the two tests above.
#[test]
fn bulk_add_invalid_date_member_is_a_batch_level_failure_not_a_bulk_transaction_error() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = editor.text();

    let good = bulk_cash("2024-04-01", "good", "expenses:g", 100);
    let bad = bulk_cash("2024-13-40", "bad date", "expenses:x", 100);

    let err = editor
        .add_transactions(&[good, bad], InsertPosition::Append)
        .unwrap_err();
    assert!(
        matches!(err, EditError::ParseInvalidAfterEdit(_)),
        "a batch-level failure, not attributed to one transaction: {err}"
    );
    assert_eq!(editor.text(), before);
}

#[test]
fn bulk_add_empty_batch_is_a_no_op() {
    let mut editor = JournalEditor::from_text("mem.journal", THREE_TXNS).unwrap();
    let before = editor.text();
    editor
        .add_transactions(&[], InsertPosition::Append)
        .unwrap();
    assert_eq!(editor.text(), before);
    assert_eq!(editor.transaction_count(), 3);
    assert!(editor.dirty_files().is_empty());
}

/// The property the bulk path exists to fix: bulk-inserting several hundred
/// transactions in ONE call must not scale like one whole-journal reparse per
/// transaction. A generous wall-clock margin (the hermetic, deterministic
/// proof — a reparse call counter asserted to be exactly 1 regardless of
/// batch size — lives in `edit.rs`'s own `#[cfg(test)]` unit tests, which can
/// see that test-only instrumentation; this integration test proves the same
/// property from the public API).
#[test]
fn bulk_add_of_many_transactions_into_an_existing_journal_completes_quickly() {
    let mut seed = String::new();
    for i in 0..300 {
        let date = format!("2020-{:02}-{:02}", (i % 12) + 1, (i % 28) + 1);
        seed.push_str(&format!(
            "{date} * seed {i}\n    expenses:seed  $1.00\n    assets:bank\n\n"
        ));
    }
    let mut editor = JournalEditor::from_text("mem.journal", &seed).unwrap();
    let existing = editor.transaction_count();

    let batch: Vec<Transaction> = (0..1000)
        .map(|i| {
            let date = format!("2024-{:02}-{:02}", (i % 12) + 1, (i % 28) + 1);
            bulk_cash(&date, &format!("bulk {i}"), "expenses:bulk", 100 + i)
        })
        .collect();

    let start = std::time::Instant::now();
    editor
        .add_transactions(&batch, InsertPosition::DateOrdered)
        .unwrap();
    let elapsed = start.elapsed();

    assert_eq!(editor.transaction_count(), existing + 1000);
    // A VERY generous margin (20s): this test runs alongside every other test
    // binary in `cargo test --workspace`, where CPU contention alone pushed a
    // sub-second-in-isolation run past 4s. The margin exists to catch a
    // regression back to O(N) reparises — which, per the QuickBooks import that found it,
    // means the operation does not finish in any practical time at all for a
    // batch this size, not "a few seconds slower" — while tolerating ordinary
    // parallel-test-suite noise. The deterministic, contention-proof version
    // of this proof is `add_transactions_reparses_the_whole_journal_exactly_once_regardless_of_batch_size`
    // in `edit.rs`'s own unit tests (a reparse-call counter asserted to be
    // exactly 1), which this integration test complements rather than
    // replaces.
    assert!(
        elapsed.as_secs_f64() < 20.0,
        "a 1000-transaction bulk add took {elapsed:?}; the whole point of the bulk path is that \
         this does not scale with N whole-journal reparses"
    );
}
