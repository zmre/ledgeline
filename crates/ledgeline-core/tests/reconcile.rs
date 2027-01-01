//! Reconciled periods: the rule for what is on a statement, what an import
//! writes for the marks its source recorded, and where the entry that closes a
//! period goes.
//!
//! Every journal written here is checked by Ledgeline's own balance check. With
//! `LEDGELINE_HLEDGER_IMPORT_CHECK=1` the ones in files are also given to
//! `hledger check`, and to `hledger1` when there is one.

use ledgeline_core::assertions::check_balance_assertions;
use ledgeline_core::edit::{EditError, EditOp, InsertPosition, JournalEditor};
use ledgeline_core::model::{Journal, Status, Transaction};
use ledgeline_core::parse_journal;
use ledgeline_core::reconcile::keep::Standing;
use ledgeline_core::reconcile::{
    AccountFlags, Ask, CheckpointSpec, Checkpoints, Checks, Corrected, Effect, FlaggedEntry,
    HeldLines, NoCheckpoint, Place, Restated, affected_by_import, finish, into_reconciled, open,
    plan_flags_with, remove,
};
use ledgeline_core::{Dec, model::AccountName, model::Commodity};
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::path::Path;

const CHECKING: &str = "assets:bank:checking";

fn parse(text: &str) -> Journal {
    parse_journal(text, "test.journal").unwrap_or_else(|error| panic!("{error}\n{text}"))
}

fn usd() -> Commodity {
    Commodity("$".to_string())
}

fn dollars(text: &str) -> Dec {
    Dec::parse(text, '.').expect("a number")
}

// ---------------------------------------------------------------------------
// The rule
// ---------------------------------------------------------------------------

/// The descriptions of `journal`'s entries whose line for `account` is on its
/// statement of `on`.
fn on_statement(journal: &Journal, account: &str, on: &str) -> Vec<String> {
    let checkpoints = Checkpoints::find(journal);
    lines(journal, account)
        .filter(|(txn, at)| checkpoints.on_statement(txn, &txn.postings[*at], &usd(), on))
        .map(|(txn, _)| txn.description.clone())
        .collect()
}

fn reconciled(journal: &Journal, account: &str) -> Vec<String> {
    let checkpoints = Checkpoints::find(journal);
    lines(journal, account)
        .filter(|(txn, at)| checkpoints.is_reconciled(txn, &txn.postings[*at], &usd()))
        .map(|(txn, _)| txn.description.clone())
        .collect()
}

fn lines<'j>(
    journal: &'j Journal,
    account: &'j str,
) -> impl Iterator<Item = (&'j Transaction, usize)> {
    journal
        .transactions
        .iter()
        .filter(|txn| txn.description != "Statement balance")
        .flat_map(|txn| (0..txn.postings.len()).map(move |at| (txn, at)))
        .filter(move |(txn, at)| txn.postings[*at].account.0 == account)
}

fn line(date: &str, name: &str, comment: &str) -> String {
    format!(
        "{date} {name}\n    {CHECKING}  $1.00{comment}\n    income:other\n\n",
        comment = if comment.is_empty() {
            String::new()
        } else {
            format!("  ; {comment}")
        }
    )
}

fn checkpoint(date: &str, more: &str) -> String {
    format!(
        "{date} * Statement balance  ; assert:, reconciled:{date}, statement:0{more}\n    \
         {CHECKING}  $0 = $0\n\n"
    )
}

#[test]
fn each_line_of_the_rule_decides_in_turn() {
    let text = [
        // 1. Its own date decides, whatever else it is tagged and dated.
        line("2026-01-05", "tagged in time", "reconciled:2026-01-31"),
        line("2026-01-05", "tagged later", "reconciled:2026-02-28"),
        line(
            "2026-02-05",
            "dated later, tagged in time",
            "reconciled:2026-01-31",
        ),
        line(
            "2026-01-05",
            "both tags",
            "outstanding:2026-01-10, reconciled:2026-01-31",
        ),
        // 2. Outstanding.
        line("2026-01-05", "outstanding", "outstanding:2026-01-31"),
        line("2026-01-05", "outstanding with no date", "outstanding:"),
        // 3. Dated after, by its own date when it has one.
        line("2026-02-05", "dated later", ""),
        line("2026-01-05", "posted later", "date:2026-02-02"),
        line("2026-02-05", "posted in time", "date:2026-01-30"),
        // 4. The first checkpoint on or after its date.
        line("2026-01-05", "plain", ""),
        line("2026-01-31", "on the day", ""),
        // Not dates, so not tags that count.
        line("2026-01-05", "not a date", "reconciled:yes"),
        checkpoint("2026-01-31", ""),
    ]
    .concat();
    assert_eq!(
        on_statement(&parse(&text), CHECKING, "2026-01-31"),
        [
            "tagged in time",
            "dated later, tagged in time",
            "both tags",
            "posted in time",
            "plain",
            "on the day",
            "not a date",
        ]
    );
}

#[test]
fn a_clearing_mark_is_not_a_reconciled_line() {
    let text = "2026-01-05 * cleared\n    assets:bank:checking  $1\n    income:other\n";
    assert!(reconciled(&parse(text), CHECKING).is_empty());
    // With no statement yet, a line by that day would be on it.
    assert_eq!(
        on_statement(&parse(text), CHECKING, "2026-01-31"),
        ["cleared"]
    );
}

#[test]
fn an_only_tagged_period_then_a_usual_one() {
    let text = [
        line("2026-01-05", "january", "reconciled:2026-01-31"),
        line("2026-01-06", "never reconciled", ""),
        line("2026-01-07", "cleared in february", "reconciled:2026-02-28"),
        checkpoint("2026-01-31", ", only-tagged:"),
        line("2026-02-05", "february", ""),
        line("2026-02-06", "still out", "outstanding:2026-02-28"),
        checkpoint("2026-02-28", ""),
    ]
    .concat();
    let journal = parse(&text);
    assert_eq!(on_statement(&journal, CHECKING, "2026-01-31"), ["january"]);
    let february = ["january", "cleared in february", "february"];
    assert_eq!(on_statement(&journal, CHECKING, "2026-02-28"), february);
    assert_eq!(reconciled(&journal, CHECKING), february);
}

#[test]
fn a_usual_period_then_an_only_tagged_one() {
    let text = [
        line("2026-01-05", "january", ""),
        line("2026-01-06", "out", "outstanding:2026-01-31"),
        checkpoint("2026-01-31", ""),
        line("2026-02-05", "february", "reconciled:2026-02-28"),
        line("2026-02-06", "never reconciled", ""),
        checkpoint("2026-02-28", ", only-tagged:"),
    ]
    .concat();
    let journal = parse(&text);
    assert_eq!(on_statement(&journal, CHECKING, "2026-01-31"), ["january"]);
    assert_eq!(
        on_statement(&journal, CHECKING, "2026-02-28"),
        ["january", "february"]
    );
}

#[test]
fn a_parents_checkpoint_covers_its_subaccounts_only_when_it_says_so() {
    let entry = "2026-01-05 in\n    assets:bank:checking  $1\n    income:other\n\n";
    let close = |sign: &str| {
        format!(
            "{entry}2026-01-31 * Statement balance  ; reconciled:2026-01-31, statement:1.00\n    \
             assets:bank  $0 {sign} $1\n"
        )
    };
    assert_eq!(reconciled(&parse(&close("=*")), CHECKING), ["in"]);
    assert!(reconciled(&parse(&close("=")), CHECKING).is_empty());
    let journal = parse(&close("=*"));
    let checkpoints = Checkpoints::find(&journal);
    let parent = &checkpoints.all()[0];
    assert!(parent.inclusive);
    assert_eq!(parent.statement, Some(dollars("1")));
    assert_eq!(
        checkpoints
            .statement_total(&journal, parent)
            .expect("adds up"),
        dollars("1")
    );
}

// ---------------------------------------------------------------------------
// What an import writes
// ---------------------------------------------------------------------------

/// Import `new` into the journal `editor` holds. A line marked `*` in `new` is
/// one the source says is reconciled. An entry whose description is in the
/// journal already is taken as held.
fn import(editor: &mut JournalEditor, new: &str) -> Vec<AccountFlags> {
    try_import(editor, new, HeldLines::Leave).expect("the import is written")
}

fn try_import(
    editor: &mut JournalEditor,
    new: &str,
    held: HeldLines,
) -> Result<Vec<AccountFlags>, EditError> {
    let source = parse(new);
    let journal = editor.journal().clone();
    let before = Standing::of(&journal).expect("adds up");
    let held_at = |txn: &Transaction| {
        journal
            .transactions
            .iter()
            .position(|held| held.description == txn.description)
    };
    let mut entries: Vec<Transaction> = source.transactions.clone();
    let flags: Vec<Vec<Option<bool>>> = entries
        .iter()
        .map(|txn| {
            let marks = txn
                .postings
                .iter()
                .map(|p| Some(p.status == Status::Cleared));
            marks.collect()
        })
        .collect();
    let places: Vec<Option<usize>> = entries.iter().map(held_at).collect();
    let plan = {
        let flagged: Vec<FlaggedEntry<'_>> = entries
            .iter()
            .zip(flags)
            .zip(&places)
            .map(|((txn, flags), place)| match *place {
                None => FlaggedEntry {
                    transaction: txn,
                    flags,
                    place: Place::New,
                },
                Some(position) => FlaggedEntry {
                    transaction: &journal.transactions[position],
                    flags,
                    place: Place::Held {
                        position,
                        editable: true,
                        joined: false,
                    },
                },
            })
            .collect();
        plan_flags_with(&journal, &flagged, &BTreeMap::new(), held).expect("adds up")
    };
    for tag in &plan.tags {
        match places[tag.entry] {
            None => tag.apply(&mut entries[tag.entry].postings[tag.posting]),
            Some(position) => {
                let index = journal.transactions[position].index;
                let print = editor.transaction_fingerprint(index).expect("is there");
                editor.apply_batch(&[(index, print, tag.ops())])?;
            }
        }
    }
    let added: Vec<Transaction> = entries
        .into_iter()
        .zip(&places)
        .filter(|(_, place)| place.is_none())
        .map(|(txn, _)| txn)
        .collect();
    editor.add_transactions(&added, InsertPosition::DateOrdered)?;
    before
        .keep(editor)
        .expect("nothing a person typed is in the way");
    editor.add_checkpoints(&plan.checkpoints)?;
    before.still_passes(editor.journal()).expect("passes");
    Ok(plan.accounts)
}

fn editor(text: &str) -> JournalEditor {
    JournalEditor::from_text("/books/main.journal", text).expect("the journal opens")
}

fn assert_checks_pass(journal: &Journal) {
    let failures = check_balance_assertions(journal).expect("adds up");
    assert!(failures.is_empty(), "{failures:?}");
    let checkpoints = Checkpoints::find(journal);
    let totals = checkpoints.statement_totals(journal);
    for (checkpoint, total) in checkpoints.all().iter().zip(totals) {
        let alone = checkpoints.statement_total(journal, checkpoint).ok();
        assert_eq!(alone, checkpoint.statement, "{checkpoint:?}");
        assert_eq!(alone, total, "{checkpoint:?}");
    }
}

fn entry(date: &str, name: &str, mark: &str, amount: &str) -> String {
    format!("{date} {name}\n    {mark}{CHECKING}  ${amount}\n    equity:other  $-{amount}\n\n")
        .replace("$--", "$")
}

#[test]
fn a_reconciled_period_is_closed_on_its_last_reconciled_day() {
    let mut books = editor("commodity $1,000.00\n");
    let new = [
        entry("2026-01-05", "pay", "* ", "1000"),
        entry("2026-01-08", "groceries", "", "-40.5"),
        entry("2026-01-12", "rent", "* ", "-200"),
        entry("2026-01-20", "later", "", "-7"),
    ]
    .concat();
    let accounts = import(&mut books, &new);
    assert_eq!(accounts.len(), 1, "{accounts:?}");
    assert_eq!(accounts[0].through.as_deref(), Some("2026-01-12"));
    assert_eq!(accounts[0].balance, Some(dollars("800")));
    assert_eq!(accounts[0].no_checkpoint, None);
    assert_eq!((accounts[0].recorded, accounts[0].unrecorded), (2, 0));
    let text = books.text();
    assert!(
        text.contains(
            "2026-01-12 * Statement balance  ; assert:, reconciled:2026-01-12, statement:800.00, from-import:\n    \
             assets:bank:checking  $0.00  = $759.50\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("$-40.5  ; outstanding:2026-01-12\n"),
        "{text}"
    );
    assert_eq!(text.matches("outstanding:").count(), 1, "{text}");
    assert_checks_pass(books.journal());
    // Nothing is left to say or write the second time.
    let before = books.text();
    assert_eq!(import(&mut books, &new), []);
    assert_eq!(books.text(), before);
}

#[test]
fn an_unreconciled_opening_balance_is_not_in_the_statement_figure() {
    let mut books = editor("");
    let new = [
        entry("2025-12-31", "opening balance", "", "500.00"),
        entry("2026-01-05", "pay", "* ", "1000.00"),
    ]
    .concat();
    let accounts = import(&mut books, &new);
    assert_eq!(accounts[0].balance, Some(dollars("1000")));
    let text = books.text();
    assert!(text.contains("statement:1000.00, from-import:\n"), "{text}");
    assert!(text.contains("$0.00  = $1500.00"), "{text}");
}

#[test]
fn entries_the_source_does_not_know_are_never_changed() {
    let held = entry("2026-01-03", "by hand", "", "25.00");
    let mut books = editor(&held);
    let new = [
        entry("2026-01-05", "pay", "* ", "1000.00"),
        entry("2026-01-06", "cafe", "", "-10.00"),
    ]
    .concat();
    let accounts = import(&mut books, &new);
    assert_eq!(accounts[0].balance, Some(dollars("1000")));
    let text = books.text();
    assert!(text.starts_with(&held), "{text}");
    assert!(
        text.contains("statement:1000.00, only-tagged:, from-import:\n"),
        "{text}"
    );
    assert!(
        text.contains("$1000.00  ; reconciled:2026-01-05\n"),
        "{text}"
    );
    assert!(!text.contains("outstanding:"), "{text}");
    assert_eq!(reconciled(books.journal(), CHECKING), ["pay"]);
}

#[test]
fn a_line_that_cleared_later_moves_to_the_next_statement() {
    let mut books = editor("");
    let first = [
        entry("2026-01-05", "pay", "* ", "1000.00"),
        entry("2026-01-06", "check 12", "", "-10.00"),
        entry("2026-01-31", "interest", "* ", "1.00"),
    ]
    .concat();
    import(&mut books, &first);
    let cleared = first.replace("check 12\n    assets", "check 12\n    * assets");

    // Nothing newer is reconciled: January's figure was right without it.
    let mut quiet = editor(&books.text());
    let accounts = import(&mut quiet, &cleared);
    assert_eq!(
        accounts[0].no_checkpoint,
        Some(NoCheckpoint::AlreadyReconciled {
            through: "2026-01-31".into()
        })
    );
    assert_eq!(
        (accounts[0].recorded, accounts[0].corrects.clone()),
        (1, Vec::new())
    );
    let text = quiet.text();
    assert!(
        text.contains("$-10.00  ; reconciled:2026-02-01\n"),
        "{text}"
    );
    assert_checks_pass(quiet.journal());

    let next = cleared + &entry("2026-02-28", "more pay", "* ", "2.00");
    let accounts = import(&mut books, &next);
    assert_eq!(accounts[0].balance, Some(dollars("993")));
    let text = books.text();
    assert!(
        text.contains("$-10.00  ; reconciled:2026-02-28\n"),
        "{text}"
    );
    assert_eq!(text.matches("Statement balance").count(), 2, "{text}");
    assert_checks_pass(books.journal());
}

#[test]
fn lines_added_to_a_period_an_import_closed_are_counted_in_it() {
    let mut books = editor("");
    import(&mut books, &entry("2026-02-28", "pay", "* ", "1000.00"));
    let accounts = import(
        &mut books,
        &[
            entry("2025-06-01", "old deposit", "* ", "30.00"),
            entry("2025-05-01", "old check", "", "-5.00"),
        ]
        .concat(),
    );
    assert_eq!(accounts[0].through.as_deref(), Some("2025-06-01"));
    assert_eq!(
        accounts[0].corrects,
        vec![Corrected {
            date: "2026-02-28".to_string(),
            computed: true,
            effect: Effect::Counted,
            checks: Checks::Own,
        }]
    );
    let text = books.text();
    assert!(text.contains("$30.00  ; reconciled:2025-06-01\n"), "{text}");
    assert!(
        text.contains("$-5.00  ; outstanding:2026-02-28\n"),
        "{text}"
    );
    assert_eq!(text.matches("Statement balance").count(), 1, "{text}");
    assert_eq!(
        reconciled(books.journal(), CHECKING),
        ["old deposit", "pay"]
    );
    // The deposit was reconciled by then, and the check never cleared.
    assert!(
        text.contains(
            "reconciled:2026-02-28, statement:1030.00, from-import:\n    \
             assets:bank:checking  $0.00  = $1025.00\n"
        ),
        "{text}"
    );
    assert_checks_pass(books.journal());

    // And earlier still, and on the very day.
    import(
        &mut books,
        &[
            entry("2024-06-01", "older", "* ", "7.00"),
            entry("2026-02-28", "that day", "* ", "2.00"),
        ]
        .concat(),
    );
    let text = books.text();
    assert!(text.contains("statement:1039.00, from-import:"), "{text}");
    assert!(text.contains("= $1032.00\n"), "{text}");
    assert_checks_pass(books.journal());
}

/// A line that moves nothing can still be marked, or not.
#[test]
fn a_line_of_zero_added_to_a_closed_period_is_not_on_its_statement() {
    let mut books = editor("");
    import(&mut books, &entry("2026-02-28", "pay", "* ", "1000.00"));
    import(&mut books, &entry("2026-01-24", "nothing", "", "0.00"));
    assert_eq!(reconciled(books.journal(), CHECKING), ["pay"]);
}

#[test]
fn a_corrected_balance_keeps_the_line_endings_of_its_file() {
    let mut first = editor("");
    import(&mut first, &entry("2026-02-28", "pay", "* ", "1000.00"));
    let mut books = editor(&first.text().replace('\n', "\r\n"));
    import(&mut books, &entry("2025-06-01", "old", "* ", "30.00"));
    let text = books.text();
    assert!(
        text.contains("statement:1030.00, from-import:\r\n"),
        "{text}"
    );
    assert!(text.contains("= $1030.00\r\n"), "{text}");
    assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
    assert_checks_pass(books.journal());
}

/// A statement's balance that a person typed is the bank's. What is imported
/// later wasn't on it, whatever the other app says.
#[test]
fn lines_added_to_a_period_a_person_closed_are_not_on_its_statement() {
    let mut books = editor(&entry("2026-02-10", "pay", "", "1000.00"));
    books
        .add_checkpoint(&closing(CHECKING, "2026-02-28", "1000"))
        .expect("reconciled");
    let accounts = import(
        &mut books,
        &[
            entry("2025-06-01", "old deposit", "* ", "30.00"),
            entry("2025-05-01", "old check", "", "-5.00"),
        ]
        .concat(),
    );
    assert_eq!(
        accounts[0].corrects,
        vec![Corrected {
            date: "2026-02-28".to_string(),
            computed: false,
            effect: Effect::Waiting,
            checks: Checks::Own,
        }]
    );
    assert_eq!(accounts[0].balance, Some(dollars("30")));
    let text = books.text();
    assert!(text.contains("$30.00  ; reconciled:2026-03-01\n"), "{text}");
    assert!(
        text.contains(
            "reconciled:2026-02-28, statement:1000.00\n    \
             assets:bank:checking  $0.00  = $1025.00\n"
        ),
        "{text}"
    );
    assert_eq!(
        on_statement(books.journal(), CHECKING, "2026-02-28"),
        ["pay"]
    );
    assert_checks_pass(books.journal());

    // An import that changes what was on it is asked about. The books are kept
    // right, and the statement's figure stays: it is the bank's.
    let before = Standing::of(books.journal()).expect("adds up");
    let mut changed = books.clone();
    let pay = changed
        .journal()
        .transactions
        .iter()
        .find(|txn| txn.description == "pay")
        .expect("is there")
        .clone();
    let print = changed
        .transaction_fingerprint(pay.index)
        .expect("is there");
    let mut other = parse(&entry("2026-02-10", "pay", "", "900.00")).transactions[0].clone();
    other.index = pay.index;
    changed
        .apply_batch(&[(pay.index, print, vec![EditOp::Replace(Box::new(other))])])
        .expect("replaced");
    before.keep(&mut changed).expect("corrected");
    assert_eq!(check_balance_assertions(changed.journal()), Ok(Vec::new()));
    let text = changed.text();
    assert!(text.contains("statement:1000.00\n"), "{text}");
    assert!(text.contains("= $925.00\n"), "{text}");
    let affected =
        affected_by_import(books.journal(), changed.journal(), &Restated::new()).expect("adds up");
    assert_eq!(
        into_reconciled(&affected).as_deref(),
        Some(
            "This changes entries in a period you have already reconciled: checking through Feb \
             28, 2026, and it won't match its statement until you have put it right."
        )
    );
}

/// The statement a late line was not on is the first one after it, so the
/// newest can still be taken back.
#[test]
fn a_late_line_waits_from_the_statement_that_covers_it() {
    let closed = |books: &mut JournalEditor| {
        for date in ["2026-01-31", "2026-02-28"] {
            books
                .add_checkpoint(&closing(CHECKING, date, "1000"))
                .expect("reconciled");
        }
    };
    let mut books = editor(&entry("2026-01-10", "pay", "", "1000.00"));
    closed(&mut books);
    import(&mut books, &entry("2026-01-20", "late", "", "-5.00"));
    assert!(
        books.text().contains("$-5.00  ; outstanding:2026-01-31\n"),
        "{}",
        books.text()
    );
    // And as it was written before that was right.
    let tagged_february = editor(&books.text().replace(
        "$-5.00  ; outstanding:2026-01-31",
        "$-5.00  ; outstanding:2026-02-28",
    ));
    for books in [books, tagged_february] {
        let ask = Ask {
            account: CHECKING.to_string(),
            commodity: usd(),
            date: "2026-02-28".to_string(),
            inclusive: None,
        };
        let again = open(&books, &ask, Some("2026-02-28")).expect("reopens");
        let ticked = again.rows.iter().filter(|row| row.ticked);
        let ticked = ticked.map(|row| row.id.clone()).collect();
        assert_eq!(
            again.difference(dollars("1000"), &ticked).expect("adds up"),
            Dec::zero()
        );
        let mut removed = books.clone();
        remove(
            &mut removed,
            CHECKING,
            &usd(),
            "2026-02-28",
            finish::Books::default(),
        )
        .expect("removed");
        assert!(
            removed
                .text()
                .contains("$-5.00  ; outstanding:2026-01-31\n"),
            "{}",
            removed.text()
        );
        assert_checks_pass(removed.journal());
    }
}

#[test]
fn a_balance_a_person_wrote_is_never_corrected() {
    let mut books =
        editor("2026-01-31 balance\n    assets:bank:checking  $0.00 = $0.00\n    equity:opening\n");
    let before = Standing::of(books.journal()).expect("adds up");
    let new = parse(&entry("2025-06-01", "old", "", "-5.00"));
    books
        .add_transactions(&new.transactions, InsertPosition::DateOrdered)
        .expect("added");
    before.keep(&mut books).expect("nothing to correct");
    let refused = before.still_passes(books.journal()).expect_err("refused");
    assert_eq!(
        refused.to_string(),
        "Your journal says assets:bank:checking holds $0.00 on Jan 31, 2026, and with these \
         entries it would hold $-5.00, so nothing was imported. Correct or remove that balance \
         (the amount after = in main.journal, line 2), or leave out the entries before it."
    );
}

#[test]
fn books_imported_before_marks_were_kept_are_left_alone_until_something_is_added() {
    let known = [
        entry("2026-01-05", "pay", "* ", "1000.00"),
        entry("2026-01-06", "cafe", "", "-10.00"),
        entry("2026-01-07", "rent", "* ", "-200.00"),
    ]
    .concat();
    let held = known.replace("    * ", "    ");
    let mut books = editor(&held);
    let accounts = import(&mut books, &known);
    assert_eq!(accounts[0].no_checkpoint, Some(NoCheckpoint::NotRecorded));
    assert_eq!((accounts[0].recorded, accounts[0].unrecorded), (0, 2));
    assert_eq!(accounts[0].balance, Some(dollars("800")));
    assert_eq!(books.text(), held);

    let more = known + &entry("2026-01-31", "interest", "* ", "1.00");
    let accounts = import(&mut books, &more);
    assert_eq!((accounts[0].recorded, accounts[0].unrecorded), (3, 0));
    assert_eq!(
        reconciled(books.journal(), CHECKING),
        ["pay", "rent", "interest"]
    );
    assert_checks_pass(books.journal());
}

#[test]
fn marks_can_be_recorded_on_books_that_hold_every_entry_already() {
    let known = [
        entry("2026-01-05", "pay", "* ", "1000.00"),
        entry("2026-01-06", "cafe", "", "-10.00"),
        entry("2026-01-07", "rent", "* ", "-200.00"),
        entry("2026-01-09", "books", "", "-7.00"),
    ]
    .concat();
    let mut books = editor(&known.replace("    * ", "    "));
    let record = |books: &mut JournalEditor| {
        try_import(books, &known, HeldLines::Record).expect("the marks are written")
    };
    let accounts = record(&mut books);
    assert_eq!((accounts[0].recorded, accounts[0].unrecorded), (2, 0));
    assert_eq!(accounts[0].no_checkpoint, None);
    assert_eq!(reconciled(books.journal(), CHECKING), ["pay", "rent"]);
    assert_checks_pass(books.journal());

    let written = books.text();
    assert_eq!(record(&mut books), []);
    assert_eq!(books.text(), written);
}

/// Two equal lines of a day can stand in for each other: a file that has the mark
/// on the other one says nothing new. Another amount or day is another line.
#[test]
fn a_mark_that_moves_between_equal_lines_changes_nothing() {
    let day = |first: &str, second: &str, amount: &str, date: &str| {
        [
            entry("2026-01-05", "first", first, "100.00"),
            entry(date, "second", second, amount),
        ]
        .concat()
    };
    for (amount, date, is_alike) in [
        ("100.00", "2026-01-05", true),
        ("90.00", "2026-01-05", false),
        ("100.00", "2026-01-04", false),
    ] {
        let mut books = editor("commodity $1,000.00\n");
        import(&mut books, &day("* ", "", amount, date));
        let written = books.text();
        import(&mut books, &day("", "* ", amount, date));
        assert_eq!(books.text() == written, is_alike, "{}", books.text());
        // A second mark is something new.
        import(&mut books, &day("* ", "* ", amount, date));
        assert_eq!(reconciled(books.journal(), CHECKING).len(), 2);
        assert_checks_pass(books.journal());
    }
}

/// A line that somebody typed is another one: the file doesn't have it, so its mark
/// isn't the file's.
#[test]
fn the_mark_of_a_line_that_was_typed_is_not_the_files() {
    let mut books = editor(&format!(
        "commodity $1,000.00\n\n2026-01-05 typed\n    {CHECKING}  $100.00  ; \
         reconciled:2026-01-31\n    income:pay\n\n"
    ));
    import(&mut books, &entry("2026-01-05", "first", "", "100.00"));
    import(&mut books, &entry("2026-01-05", "first", "* ", "100.00"));
    assert_eq!(reconciled(books.journal(), CHECKING), ["typed", "first"]);
    assert_checks_pass(books.journal());
}

#[test]
fn a_reconciled_line_of_units_is_tagged_without_a_checkpoint() {
    let mut books = editor("");
    let accounts = import(
        &mut books,
        "2026-01-05 buy\n    * assets:broker  4 ACME @ $10.00\n    * assets:broker  $-40.00\n",
    );
    let units = accounts.iter().find(|a| a.commodity.0 == "ACME");
    assert_eq!(
        units.and_then(|a| a.no_checkpoint.clone()),
        Some(NoCheckpoint::Units)
    );
    let text = books.text();
    assert!(
        text.contains("4 ACME @ $10.00  ; reconciled:2026-01-05\n"),
        "{text}"
    );
    assert!(text.contains("statement:-40.00, from-import:\n"), "{text}");
}

// ---------------------------------------------------------------------------
// Where a checkpoint goes
// ---------------------------------------------------------------------------

struct Books {
    dir: tempfile::TempDir,
    editor: JournalEditor,
}

impl Books {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::TempDir::new().expect("temp dir");
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).expect("write");
        }
        let editor = JournalEditor::open(dir.path().join(files[0].0)).expect("opens");
        Self { dir, editor }
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).expect("read")
    }

    fn save_and_check(&mut self, main: &str) {
        assert_checks_pass(self.editor.journal());
        self.editor.save().expect("saves");
        assert_hledger_accepts(&self.dir.path().join(main));
    }
}

fn assert_hledger_accepts(journal: &Path) {
    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_none() {
        return;
    }
    for hledger in ["hledger", "hledger1"] {
        let output = match std::process::Command::new(hledger)
            .args(["-n", "-f"])
            .arg(journal)
            .arg("check")
            .output()
        {
            Ok(output) => output,
            Err(error) if hledger == "hledger1" => {
                eprintln!("no hledger1 here: {error}");
                continue;
            }
            Err(error) => panic!("{hledger} runs: {error}"),
        };
        assert!(
            output.status.success(),
            "{hledger}: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            std::fs::read_to_string(journal).unwrap_or_default()
        );
    }
}

fn closing(account: &str, date: &str, statement: &str) -> CheckpointSpec {
    CheckpointSpec {
        account: AccountName(account.to_string()),
        commodity: usd(),
        date: date.to_string(),
        statement: dollars(statement),
        only_tagged: false,
        inclusive: false,
        computed: false,
    }
}

#[test]
fn a_checkpoint_goes_after_everything_of_its_day() {
    let text = [
        entry("2026-01-05", "first", "", "1.00"),
        entry("2026-01-31", "same day", "", "2.00"),
        "2026-01-31 elsewhere\n    expenses:food  $3.00\n    assets:cash\n\n".to_string(),
        entry("2026-02-01", "next day", "", "4.00"),
    ]
    .concat();
    let mut books = Books::new(&[("main.journal", &text)]);
    books
        .editor
        .add_checkpoint(&closing(CHECKING, "2026-01-31", "3"))
        .expect("written");
    let order: Vec<String> = books
        .editor
        .journal()
        .transactions
        .iter()
        .map(|txn| txn.description.clone())
        .collect();
    assert_eq!(
        order,
        [
            "first",
            "same day",
            "elsewhere",
            "Statement balance",
            "next day"
        ]
    );
    books.save_and_check("main.journal");
    assert!(books.read("main.journal").contains("$0.00  = $3.00\n"));
}

#[test]
fn a_checkpoint_goes_in_the_file_read_last() {
    // The same day in both files: hledger reads the second one later.
    let mut books = Books::new(&[
        ("main.journal", "include a.journal\ninclude b.journal\n"),
        ("a.journal", &entry("2026-01-31", "in a", "", "1.00")),
        (
            "b.journal",
            &[
                entry("2026-01-31", "in b", "", "2.00"),
                entry("2026-03-01", "later", "", "9.00"),
            ]
            .concat(),
        ),
    ]);
    books
        .editor
        .add_checkpoint(&closing(CHECKING, "2026-01-31", "3"))
        .expect("written");
    books.save_and_check("main.journal");
    assert!(!books.read("a.journal").contains("Statement balance"));
    let b = books.read("b.journal");
    assert!(b.find("Statement balance") < b.find("later"), "{b}");
}

#[test]
fn a_file_included_part_way_through_does_not_escape_the_check() {
    // The included file's posting is of the statement's day and is read after
    // the main file's own entry of that day.
    let main = format!(
        "{}include a.journal\n\n{}",
        entry("2026-01-31", "same day", "", "1.00"),
        entry("2026-01-10", "below the include", "", "5.00"),
    );
    let mut books = Books::new(&[
        ("main.journal", &main),
        ("a.journal", &entry("2026-01-31", "included", "", "2.00")),
    ]);
    books
        .editor
        .add_checkpoint(&closing(CHECKING, "2026-01-31", "8"))
        .expect("written");
    books.save_and_check("main.journal");
    assert!(books.read("main.journal").contains("$0.00  = $8.00\n"));
}

#[test]
fn a_postings_own_date_decides_what_the_books_hold() {
    let own_date = |date: &str, name: &str, own: &str, amount: &str| {
        format!(
            "{date} {name}\n    {CHECKING}  ${amount}  ; date:{own}\n    equity:other  $-{amount}\n\n"
        )
    };
    let text = [
        own_date("2026-01-30", "counts later", "2026-02-02", "1.00"),
        own_date("2026-01-20", "counts that day", "2026-01-31", "2.00"),
        entry("2026-01-31", "same day", "", "4.00"),
        own_date("2026-02-03", "counts earlier", "2026-01-30", "8.00"),
    ]
    .concat();
    let mut books = Books::new(&[("main.journal", &text)]);
    books
        .editor
        .add_checkpoint(&closing(CHECKING, "2026-01-31", "14"))
        .expect("written");
    books.save_and_check("main.journal");
    let main = books.read("main.journal");
    assert!(main.contains("$0.00  = $14.00\n"), "{main}");
    let sorted = books
        .editor
        .sort_sources(&books.editor.dirty_sources())
        .expect("sorts");
    assert_eq!(sorted, 0);
}

#[test]
fn a_posting_of_that_day_written_under_a_later_one_leaves_no_place() {
    let text = [
        entry("2026-01-05", "first", "", "1.00"),
        format!(
            "2026-02-03 late\n    {CHECKING}  $8.00  ; date:2026-01-31\n    equity:other  $-8.00\n"
        ),
    ]
    .concat();
    let mut books = Books::new(&[("main.journal", &text)]);
    let refused = books
        .editor
        .add_checkpoint(&closing(CHECKING, "2026-01-31", "9"));
    assert!(
        matches!(&refused, Err(EditError::CheckpointRefused { accounts }) if accounts == &[CHECKING]),
        "{refused:?}"
    );
    assert!(books.editor.dirty_files().is_empty());
    assert_eq!(books.editor.text(), text);
}

#[test]
fn a_checkpoint_still_passes_once_the_file_is_sorted() {
    // Out of order: the statement's day is above an earlier one.
    let text = [
        entry("2026-01-31", "same day", "", "1.00"),
        entry("2026-02-10", "later", "", "2.00"),
        entry("2026-01-10", "earlier, below", "", "4.00"),
        entry("2026-01-31", "same day, below", "", "8.00"),
    ]
    .concat();
    let mut books = Books::new(&[("main.journal", &text)]);
    let spec = closing(CHECKING, "2026-01-31", "13");
    books.editor.add_checkpoint(&spec).expect("written");
    assert_checks_pass(books.editor.journal());
    let dirty = books.editor.dirty_sources();
    assert!(books.editor.sort_sources(&dirty).expect("sorts") > 0);
    books
        .editor
        .verify_checkpoints(std::slice::from_ref(&spec))
        .expect("still passes");
    books.save_and_check("main.journal");
}

#[test]
fn a_parent_and_its_subaccount_each_have_their_own_statement() {
    let text = "2026-01-05 both\n    assets:bank  $1.00\n    assets:bank:checking  $2.00\n    \
                equity:other\n";
    let mut books = Books::new(&[("main.journal", text)]);
    books
        .editor
        .add_checkpoints(&[
            closing("assets:bank", "2026-01-31", "1"),
            closing(CHECKING, "2026-01-31", "2"),
        ])
        .expect("written");
    books.save_and_check("main.journal");
    let both = CheckpointSpec {
        inclusive: true,
        ..closing("assets:bank", "2026-02-28", "3")
    };
    books.editor.add_checkpoint(&both).expect("written");
    books.save_and_check("main.journal");
    assert!(books.read("main.journal").contains("$0.00  =* $3.00\n"));
}

#[test]
fn a_statement_figure_that_does_not_add_up_is_refused() {
    let text = entry("2026-01-05", "one", "", "1.00");
    let mut books = editor(&text);
    let refused = books.add_checkpoint(&closing(CHECKING, "2026-01-31", "2"));
    assert!(matches!(refused, Err(EditError::CheckpointRefused { .. })));
    assert_eq!(books.text(), text);
}

// ---------------------------------------------------------------------------
// Any marks at all
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Mark {
    day: u32,
    account: usize,
    cents: i32,
    /// Reconciled in the first export, and in the second.
    first: bool,
    second: bool,
    /// Only in the second export.
    added: bool,
}

const ACCOUNTS: [&str; 3] = ["assets:bank", "assets:bank:savings", "liabilities:visa"];

fn mark() -> impl Strategy<Value = Mark> {
    (
        1_u32..=59,
        0_usize..3,
        -500_i32..500,
        any::<bool>(),
        any::<bool>(),
        prop::bool::weighted(0.3),
    )
        .prop_map(|(day, account, cents, first, second, added)| Mark {
            day,
            account,
            cents,
            first: first && !added,
            second: second || (first && !added),
            added,
        })
}

fn export(marks: &[Mark], second: bool) -> String {
    marks
        .iter()
        .enumerate()
        .filter(|(_, mark)| second || !mark.added)
        .map(|(n, mark)| {
            let date = if mark.day > 31 {
                format!("2026-02-{:02}", mark.day - 31)
            } else {
                format!("2026-01-{:02}", mark.day)
            };
            let on = if second { mark.second } else { mark.first };
            let sign = if on { "* " } else { "" };
            let cents = mark.cents.unsigned_abs();
            let minus = if mark.cents < 0 { "-" } else { "" };
            format!(
                "{date} e{n}\n    {sign}{}  ${minus}{}.{:02}\n    equity:other\n\n",
                ACCOUNTS[mark.account],
                cents / 100,
                cents % 100
            )
        })
        .collect()
}

fn assert_marks(books: &JournalEditor, marks: &[Mark], second: bool) {
    let journal = books.journal();
    let checkpoints = Checkpoints::find(journal);
    for txn in &journal.transactions {
        let Some(n) = txn
            .description
            .strip_prefix('e')
            .and_then(|n| n.parse::<usize>().ok())
        else {
            continue;
        };
        // Marks added only to lines already here, in an account nothing was
        // ever recorded for, are reported and not written: the books may be
        // from a version that recorded none.
        let recorded = marks.iter().any(|mark| {
            mark.account == marks[n].account && (mark.first || (mark.added && mark.second))
        });
        let expected = if second && recorded {
            marks[n].second
        } else {
            marks[n].first
        };
        assert_eq!(
            checkpoints.is_reconciled(txn, &txn.postings[0], &usd()),
            expected,
            "e{n}\n{}",
            books.text()
        );
        assert!(!checkpoints.is_reconciled(txn, &txn.postings[1], &usd()));
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 400,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn any_marks_are_read_back_exactly(marks in prop::collection::vec(mark(), 1..24)) {
        let mut books = editor("commodity $1,000.00\n");
        import(&mut books, &export(&marks, false));
        assert_checks_pass(books.journal());
        assert_marks(&books, &marks, false);

        let once = books.text();
        prop_assert_eq!(import(&mut books, &export(&marks, false)), vec![]);
        prop_assert_eq!(books.text(), once);

        // Later marks, and entries that may land in a closed period.
        import(&mut books, &export(&marks, true));
        assert_marks(&books, &marks, true);
    }
}
