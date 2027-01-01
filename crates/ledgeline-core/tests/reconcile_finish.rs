//! Reconciling an account against a statement: what there is to tick, what
//! finishing writes, taking it back, and changing a period that is closed.
//!
//! Everything written goes through Ledgeline's own balance check. With
//! `LEDGELINE_HLEDGER_IMPORT_CHECK=1` it also goes to `hledger check`, and to
//! `hledger1` when there is one.

use ledgeline_core::assertions::check_balance_assertions;
use ledgeline_core::edit::{EditOp, JournalEditor};
use ledgeline_core::model::{Commodity, Status, Tindex};
use ledgeline_core::reconcile::keep::Standing;
use ledgeline_core::reconcile::periods::{PeriodState, check_periods};
use ledgeline_core::reconcile::{
    Adjust, Ask, Books, Checkpoints, Finish, Finished, Group, Locked, ReconcileError, Restated,
    Session, Touched, adjust, affected, affected_by_import, finish, into_reconciled, open, remove,
    set_aside, settle, settle_added, usual_account,
};
use ledgeline_core::{Dec, Journal};
use proptest::prelude::*;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

const CHECKING: &str = "assets:bank:checking";
const PLAIN: Books = Books {
    auto: false,
    sorted: false,
};

fn dec(text: &str) -> Dec {
    Dec::parse(text, '.').expect("a number")
}

fn commodity(symbol: &str) -> Commodity {
    Commodity(symbol.to_string())
}

fn ask(account: &str, date: &str) -> Ask {
    Ask {
        account: account.to_string(),
        commodity: commodity("$"),
        date: date.to_string(),
        inclusive: None,
    }
}

/// Books in a folder of their own.
struct Folder {
    dir: tempfile::TempDir,
    editor: JournalEditor,
    main: String,
}

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::TempDir::new().expect("temp dir");
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            std::fs::write(path, text).expect("write");
        }
        let main = files[0].0.to_string();
        let editor = JournalEditor::open(dir.path().join(&main)).expect("opens");
        Self { dir, editor, main }
    }

    fn one(text: &str) -> Self {
        Self::new(&[("books.journal", text)])
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).expect("read")
    }

    fn session(&self, ask: &Ask) -> Session {
        open(&self.editor, ask, None).expect("a session")
    }

    /// Tick the entries described, and only those.
    fn tick(&self, session: &Session, names: &[&str]) -> HashSet<String> {
        let journal = self.editor.journal();
        names
            .iter()
            .map(|name| {
                session
                    .rows
                    .iter()
                    .find(|row| journal.transactions[row.position].description == *name)
                    .unwrap_or_else(|| panic!("no row {name}"))
                    .id
                    .clone()
            })
            .collect()
    }

    /// Reconcile `ask` with `names` ticked, save, and check it with hledger.
    fn finish(
        &mut self,
        ask: &Ask,
        statement: &str,
        names: &[&str],
    ) -> Result<Finished, ReconcileError> {
        self.finish_as(ask, statement, names, true, PLAIN)
    }

    fn finish_as(
        &mut self,
        ask: &Ask,
        statement: &str,
        names: &[&str],
        mark_cleared: bool,
        books: Books,
    ) -> Result<Finished, ReconcileError> {
        let session = self.session(ask);
        let request = Finish {
            ask: ask.clone(),
            reopen: None,
            statement: dec(statement),
            ticked: self.tick(&session, names),
            revision: session.revision,
            mark_cleared,
        };
        let finished = finish(&mut self.editor, &request, books)?;
        self.save();
        Ok(finished)
    }

    fn save(&mut self) {
        assert_true(self.editor.journal());
        self.editor.save().expect("saves");
        assert_hledger_accepts(&self.dir.path().join(&self.main), &["hledger", "hledger1"]);
    }

    fn states(&self) -> Vec<PeriodState> {
        states(self.editor.journal())
    }

    fn index(&self, name: &str) -> Tindex {
        self.editor
            .journal()
            .transactions
            .iter()
            .find(|txn| txn.description == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .index
    }
}

fn states(journal: &Journal) -> Vec<PeriodState> {
    let checkpoints = Checkpoints::find(journal);
    check_periods(journal, &checkpoints)
        .iter()
        .map(|period| period.state)
        .collect()
}

/// Every balance check passes and every statement matches.
fn assert_true(journal: &Journal) {
    let failures = check_balance_assertions(journal).expect("adds up");
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(
        states(journal)
            .iter()
            .all(|state| *state == PeriodState::Matches)
    );
}

fn assert_hledger_accepts(journal: &Path, which: &[&str]) {
    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_none() {
        return;
    }
    for hledger in which {
        let output = match std::process::Command::new(hledger)
            .args(["-n", "-f"])
            .arg(journal)
            .arg("check")
            .output()
        {
            Ok(output) => output,
            Err(error) if *hledger == "hledger1" => {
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

fn refused(result: Result<impl std::fmt::Debug, ReconcileError>) -> String {
    result.expect_err("refused").to_string()
}

const MARCH: &str = "\
2026-03-01 * Opening balance
    assets:bank:checking    $1000.00
    equity:opening

2026-03-10 Groceries
    expenses:food            $100.00
    assets:bank:checking

2026-03-20 Card payment
    liabilities:visa         $200.00
    assets:bank:checking    $-200.00  ; thanks

2026-03-28 (1007) Landlord
    expenses:rent            $300.00
    assets:bank:checking    $-300.00

2026-03-31 Bank fee
    expenses:fees             $10.00
    assets:bank:checking     $-10.00

2026-04-02 Cafe
    expenses:food              $4.00
    assets:bank:checking      $-4.00

2026-05-02 Far away
    expenses:food              $4.00
    assets:bank:checking      $-4.00
";

const ON_MARCH: [&str; 4] = ["Opening balance", "Groceries", "Card payment", "Bank fee"];

/// March, reconciled with the rent check still out.
fn march() -> Folder {
    let mut books = Folder::one(MARCH);
    books
        .finish(&ask(CHECKING, "2026-03-31"), "690.00", &ON_MARCH)
        .expect("finishes");
    books
}

// ---------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------

fn listed(books: &Folder, session: &Session) -> Vec<(String, Group, bool)> {
    let journal = books.editor.journal();
    session
        .rows
        .iter()
        .map(|row| {
            (
                journal.transactions[row.position].description.clone(),
                row.group,
                row.ticked,
            )
        })
        .collect()
}

#[test]
fn a_first_statement_offers_everything_so_far_and_a_week_more() {
    let books = Folder::one(MARCH);
    let session = books.session(&ask(CHECKING, "2026-03-31"));
    assert_eq!(session.previous, None);
    assert_eq!(session.opening, Dec::zero());
    assert!(!session.owed && !session.inclusive);
    let row = |name: &str, group, ticked| (name.to_string(), group, ticked);
    assert_eq!(
        listed(&books, &session),
        [
            row("Opening balance", Group::Current, true),
            row("Groceries", Group::Current, false),
            row("Card payment", Group::Current, false),
            row("Landlord", Group::Current, false),
            row("Bank fee", Group::Current, false),
            row("Cafe", Group::After, false),
        ]
    );
}

#[test]
fn the_next_statement_starts_where_this_one_ended() {
    let books = march();
    let session = books.session(&ask(CHECKING, "2026-04-30"));
    let previous = session.previous.as_ref().expect("March");
    assert_eq!(previous.date, "2026-03-31");
    assert_eq!(previous.statement, Some(dec("690.00")));
    assert_eq!(session.opening, dec("690.00"));
    let row = |name: &str, group| (name.to_string(), group, false);
    assert_eq!(
        listed(&books, &session),
        [
            row("Landlord", Group::Waiting),
            row("Cafe", Group::Current),
            row("Far away", Group::After)
        ]
    );
}

#[test]
fn a_change_before_the_statement_shows_in_where_it_starts() {
    let mut books = march();
    let index = books.index("Groceries");
    books
        .editor
        .set_posting_account(index, 0, "expenses:household")
        .expect("edited");
    let same = books.session(&ask(CHECKING, "2026-04-30"));
    assert_eq!(same.opening, dec("690.00"));
    books.editor.delete_transaction(index).expect("deleted");
    let session = books.session(&ask(CHECKING, "2026-04-30"));
    assert_eq!(session.opening, dec("790.00"));
    assert_eq!(
        session.previous.expect("March").statement,
        Some(dec("690.00"))
    );
}

#[test]
fn a_tick_is_kept_while_the_payment_is_the_same() {
    let before = Folder::one(MARCH);
    let ids = |books: &Folder| -> HashSet<String> {
        let session = books.session(&ask(CHECKING, "2026-03-31"));
        session.rows.into_iter().map(|row| row.id).collect()
    };
    let old = ids(&before);
    // Another category, a note, a mark, and an entry put in above it.
    let moved = MARCH
        .replace(
            "expenses:food            $100",
            "expenses:home            $100",
        )
        .replace("; thanks", "; many thanks")
        .replace("2026-03-28 (1007)", "2026-03-28 * (1007)");
    let text = format!("2026-03-02 New\n    a  $1\n    {CHECKING}\n\n{moved}");
    let new = ids(&Folder::one(&text));
    assert_eq!(new.len(), old.len() + 1);
    assert!(old.is_subset(&new));
    // Another amount is another payment.
    let new = ids(&Folder::one(
        &MARCH
            .replace("$-200.00", "$-201.00")
            .replace("$200.00", "$201.00"),
    ));
    assert_eq!(old.difference(&new).count(), 1);
}

#[test]
fn two_entries_that_say_the_same_are_two_rows() {
    let coffee = format!("2026-03-05 Coffee\n    expenses:food  $4\n    {CHECKING}\n\n");
    let books = Folder::one(&format!("{coffee}{coffee}"));
    let session = books.session(&ask(CHECKING, "2026-03-31"));
    assert_eq!(session.rows.len(), 2);
    assert_ne!(session.rows[0].id, session.rows[1].id);
}

#[test]
fn a_statement_that_is_reconciled_is_not_reconciled_twice() {
    let books = march();
    for date in ["2026-03-31", "2026-03-15"] {
        let error = open(&books.editor, &ask(CHECKING, date), None).expect_err("refused");
        assert!(matches!(error, ReconcileError::AlreadyReconciled { .. }));
        assert_eq!(
            error.to_string(),
            "checking is already reconciled through Mar 31, 2026. Pick a later statement, or \
             reopen that one"
        );
    }
    let error = open(&books.editor, &ask(CHECKING, "soon"), None).expect_err("refused");
    assert!(matches!(error, ReconcileError::BadDate(_)));
}

/// A name typed wrong must not get a statement of its own.
#[test]
fn an_account_with_nothing_in_it_has_no_statement() {
    let books = Folder::one(MARCH);
    for (account, date) in [
        ("assets:bank:chequing", "2026-03-31"),
        (CHECKING, "2020-01-31"),
    ] {
        let error = open(&books.editor, &ask(account, date), None).expect_err("nothing there");
        assert!(matches!(error, ReconcileError::Empty { .. }), "{error}");
    }

    // Nor under a parent whose statement would take it in.
    let mut books = Folder::one(MARCH);
    let bank = Ask {
        inclusive: Some(true),
        ..ask("assets:bank", "2026-03-31")
    };
    let session = open(&books.editor, &bank, None).expect("a session");
    let ticked = session.suggested();
    let short = session.difference(Dec::zero(), &ticked).expect("adds up");
    let request = Finish {
        ask: bank,
        reopen: None,
        statement: Dec::zero().sub(short).expect("negated"),
        ticked,
        revision: session.revision,
        mark_cleared: false,
    };
    finish(&mut books.editor, &request, PLAIN).expect("finishes");
    for account in [
        "assets:bank:chequing",
        "assets:bank:x\nP 2026-01-01 $ 2 EUR",
    ] {
        let error = open(&books.editor, &ask(account, "2026-04-30"), None).expect_err("nothing");
        assert!(matches!(error, ReconcileError::Empty { .. }), "{error}");
    }
}

#[test]
fn an_account_of_shares_is_not_a_bank_statement() {
    let books = Folder::one(
        "2026-03-01 Buy\n    assets:broker  10 AAPL {$50.00} @ $50.00\n    assets:broker  $-500.00\n",
    );
    let shares = Ask {
        commodity: commodity("AAPL"),
        ..ask("assets:broker", "2026-03-31")
    };
    let error = open(&books.editor, &shares, None).expect_err("refused");
    assert!(matches!(error, ReconcileError::Units { .. }), "{error}");
    assert_eq!(
        books
            .session(&ask("assets:broker", "2026-03-31"))
            .rows
            .len(),
        1
    );
}

// ---------------------------------------------------------------------------
// Finishing
// ---------------------------------------------------------------------------

#[test]
fn finishing_writes_a_mark_per_tick_a_tag_per_exception_and_one_entry() {
    let mut books = Folder::one(MARCH);
    let finished = books
        .finish(&ask(CHECKING, "2026-03-31"), "690", &ON_MARCH)
        .expect("finishes");
    assert_eq!(
        (finished.ticked, finished.marked, finished.outstanding),
        (4, 3, 1)
    );
    let expected = MARCH
        .replace("2026-03-10 Gro", "2026-03-10 * Gro")
        .replace(
            "    assets:bank:checking    $-200.00",
            "    * assets:bank:checking    $-200.00",
        )
        .replace("$-300.00\n", "$-300.00  ; outstanding:2026-03-31\n")
        .replace("2026-03-31 Bank fee", "2026-03-31 * Bank fee")
        .replace(
            "     $-10.00\n\n",
            "     $-10.00\n\n2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, \
             statement:690.00\n    assets:bank:checking  $0.00  = $390.00\n\n",
        );
    assert_eq!(books.read("books.journal"), expected);
}

#[test]
fn without_marks_only_the_exceptions_are_touched() {
    let mut books = Folder::one(MARCH);
    let finished = books
        .finish_as(&ask(CHECKING, "2026-03-31"), "690", &ON_MARCH, false, PLAIN)
        .expect("finishes");
    assert_eq!(finished.marked, 0);
    let text = books.read("books.journal");
    assert_eq!(
        text.matches(" * ").count(),
        MARCH.matches(" * ").count() + 1
    );
    assert_eq!(books.states(), [PeriodState::Matches]);
}

#[test]
fn anything_but_an_exact_match_writes_nothing() {
    for (statement, apart) in [
        ("690.01", "$0.01"),
        ("689.99", "$0.01"),
        ("-690", "$1380.00"),
    ] {
        let mut books = Folder::one(MARCH);
        let error = refused(books.finish(&ask(CHECKING, "2026-03-31"), statement, &ON_MARCH));
        assert_eq!(
            error,
            format!(
                "it doesn't match yet: your statement and the entries you ticked are {apart} apart"
            )
        );
        assert_eq!(books.editor.text(), MARCH);
        assert_eq!(books.read("books.journal"), MARCH);
    }
}

#[test]
fn a_second_press_writes_nothing_more() {
    let mut books = Folder::one(MARCH);
    let session = books.session(&ask(CHECKING, "2026-03-31"));
    let request = Finish {
        ask: ask(CHECKING, "2026-03-31"),
        reopen: None,
        statement: dec("690"),
        ticked: books.tick(&session, &ON_MARCH),
        revision: session.revision,
        mark_cleared: true,
    };
    finish(&mut books.editor, &request, PLAIN).expect("finishes");
    let once = books.editor.text();
    let error = finish(&mut books.editor, &request, PLAIN).expect_err("refused");
    assert!(matches!(error, ReconcileError::AlreadyReconciled { .. }));
    assert_eq!(books.editor.text(), once);
}

/// The ticks were made against books that have moved on. Even when the sum is
/// right by luck, nothing is written.
#[test]
fn books_that_changed_since_are_looked_at_again_first() {
    let changes = [
        // Added, and its amount taken off the statement's.
        format!("{MARCH}\n2026-03-30 New\n    expenses:food  $1\n    {CHECKING}\n"),
        MARCH.replace("(1007) Landlord", "(1007) Landlady"),
        MARCH.replace("2026-03-28 (", "2026-03-28 * ("),
        MARCH.replace("$-300.00", "$-300.00  ; outstanding:2026-02-28"),
    ];
    for changed in changes {
        let books = Folder::one(MARCH);
        let session = books.session(&ask(CHECKING, "2026-03-31"));
        let request = Finish {
            ask: ask(CHECKING, "2026-03-31"),
            reopen: None,
            statement: dec("690"),
            ticked: books.tick(&session, &ON_MARCH),
            revision: session.revision,
            mark_cleared: true,
        };
        let mut books = Folder::one(&changed);
        let error = finish(&mut books.editor, &request, PLAIN).expect_err("refused");
        assert!(matches!(error, ReconcileError::Changed), "{error}");
        assert_eq!(books.editor.text(), changed);
    }
    // What can't matter doesn't get in the way.
    let books = Folder::one(MARCH);
    let session = books.session(&ask(CHECKING, "2026-03-31"));
    let recategorized = MARCH.replace("expenses:rent ", "expenses:home ");
    let again = Folder::one(&recategorized).session(&ask(CHECKING, "2026-03-31"));
    assert_eq!(session.revision, again.revision);
}

#[test]
fn an_entry_dated_after_the_statement_is_never_on_it() {
    let mut books = Folder::one(MARCH);
    let names = [&ON_MARCH[..], &["Cafe"]].concat();
    let error = refused(books.finish(&ask(CHECKING, "2026-03-31"), "686", &names));
    assert_eq!(
        error,
        "“Cafe” on Apr 2, 2026 is dated after the statement. Change its date to Mar 31, 2026 or \
         earlier, or leave it for the next one"
    );
}

#[test]
fn a_waiting_check_that_clears_moves_to_the_statement_it_cleared_on() {
    let mut books = march();
    let april = ask(CHECKING, "2026-04-30");
    let finished = books
        .finish(&april, "386", &["Landlord", "Cafe"])
        .expect("finishes");
    assert_eq!(finished.outstanding, 0);
    let text = books.read("books.journal");
    assert!(
        text.contains("$-300.00  ; reconciled:2026-04-30\n"),
        "{text}"
    );
    assert!(!text.contains("outstanding:"));
    assert_eq!(books.states(), [PeriodState::Matches; 2]);
}

#[test]
fn a_check_that_never_clears_keeps_its_first_tag() {
    let mut books = march();
    let finished = books
        .finish(&ask(CHECKING, "2026-04-30"), "686", &["Cafe"])
        .expect("finishes");
    assert_eq!(finished.outstanding, 1);
    let text = books.read("books.journal");
    assert_eq!(text.matches("outstanding:2026-03-31").count(), 1);
    assert_eq!(text.matches("outstanding:").count(), 1);
}

#[test]
fn what_you_owe_on_a_card_is_negative_in_the_books() {
    let mut books = Folder::one(
        "2026-03-02 Bistro\n    expenses:food  $40.00\n    liabilities:visa\n\n\
         2026-03-20 Payment\n    liabilities:visa  $25.00\n    assets:bank:checking\n",
    );
    let march = ask("liabilities:visa", "2026-03-31");
    assert!(books.session(&march).owed);
    books
        .finish(&march, "-15.00", &["Bistro", "Payment"])
        .expect("finishes");
    let text = books.read("books.journal");
    assert!(text.contains("statement:-15.00\n"), "{text}");
    // The other side of the payment is checking's own to clear.
    assert!(
        text.contains("2026-03-20 Payment\n    * liabilities:visa  $25.00"),
        "{text}"
    );
}

#[test]
fn each_currency_of_an_account_has_its_own_statement() {
    let mut books = Folder::one(
        "2026-03-02 In\n    assets:multi  $40.00\n    income:a\n\n\
         2026-03-03 In euros\n    assets:multi  30.00 EUR\n    income:a\n\n\
         2026-03-04 Fee\n    assets:multi  -2.00 EUR\n    expenses:fees\n",
    );
    let euros = Ask {
        commodity: commodity("EUR"),
        ..ask("assets:multi", "2026-03-31")
    };
    books.finish(&euros, "30", &["In euros"]).expect("finishes");
    books
        .finish(&ask("assets:multi", "2026-03-15"), "40", &["In"])
        .expect("an earlier day in the other currency");
    assert_eq!(books.states(), [PeriodState::Matches; 2]);
}

/// `EUR 30 + $5` in one posting has one line, and so one tag, for both.
#[test]
fn a_tag_that_would_answer_for_two_currencies_is_refused() {
    let mut books = Folder::one(
        "2026-03-02 In\n    income:a  $-40.00\n    income:a  -30.00 EUR\n    assets:multi\n\n\
         2026-03-03 More\n    income:a  -1.00 EUR\n    assets:multi\n",
    );
    let euros = Ask {
        commodity: commodity("EUR"),
        ..ask("assets:multi", "2026-03-31")
    };
    books
        .finish(&euros, "31", &["In", "More"])
        .expect("finishes");
    let before = books.editor.text();
    let error = refused(books.finish(&ask("assets:multi", "2026-03-31"), "0", &[]));
    assert!(
        error.contains("it would have changed what is on the multi statement of Mar 31, 2026"),
        "{error}"
    );
    assert_eq!(books.editor.text(), before);
}

#[test]
fn a_parent_takes_in_its_subaccounts_unless_they_have_statements() {
    let text = "\
2026-03-02 Save
    assets:save:holiday    $10.00
    assets:save             $5.00
    income:pay

2026-03-03 Car
    assets:save:car         $3.00
    income:pay
";
    let march = ask("assets:save", "2026-03-31");
    let mut books = Folder::one(text);
    let session = books.session(&march);
    assert!(session.inclusive);
    assert_eq!(session.rows.len(), 3);
    let all: HashSet<String> = session.rows.iter().map(|row| row.id.clone()).collect();
    let request = Finish {
        ask: march.clone(),
        reopen: None,
        statement: dec("18"),
        ticked: all,
        revision: session.revision,
        mark_cleared: true,
    };
    finish(&mut books.editor, &request, PLAIN).expect("finishes");
    books.save();
    assert!(books.read("books.journal").contains("$0.00  =* $18.00"));

    // One of them reconciled by itself first.
    let mut books = Folder::one(text);
    books
        .finish(&ask("assets:save:car", "2026-03-31"), "3", &["Car"])
        .expect("finishes");
    let session = books.session(&march);
    assert!(!session.inclusive);
    assert_eq!(session.rows.len(), 1);
    let wide = Ask {
        inclusive: Some(true),
        ..march.clone()
    };
    let error = open(&books.editor, &wide, None).expect_err("refused");
    assert_eq!(
        error.to_string(),
        "assets:save:car has statements of its own, so save has to be reconciled without its \
         subaccounts"
    );
    books.finish(&march, "5", &["Save"]).expect("finishes");
}

#[test]
fn the_same_day_an_own_date_and_included_files_all_pass() {
    let mut books = Folder::new(&[
        (
            "books.journal",
            "include 2026/03.journal\n\n2026-03-31 Same day here\n    expenses:a  $2.00\n    \
             assets:bank:checking\n\ninclude 2026/04.journal\n",
        ),
        (
            "2026/03.journal",
            "2026-03-05 Pay\n    assets:bank:checking  $100.00\n    income:pay\n\n\
             2026-03-30 Posted later\n    expenses:a  $3.00\n    assets:bank:checking  $-3.00  \
             ; date:2026-04-02\n",
        ),
        (
            "2026/04.journal",
            "2026-04-01 Posted in time\n    expenses:a  $4.00\n    assets:bank:checking  $-4.00  \
             ; date:2026-03-31\n",
        ),
    ]);
    // The April entry counts on March 31 and is read last, under a later date.
    let march = ask(CHECKING, "2026-03-31");
    let error = refused(books.finish(&march, "94", &["Pay", "Same day here", "Posted in time"]));
    assert!(
        error.starts_with(
            "nothing was written: an entry of checking for Mar 31, 2026 is written further down"
        ),
        "{error}"
    );

    let mut books = Folder::new(&[
        (
            "books.journal",
            "include 2026/03.journal\n\n2026-03-31 Same day here\n    expenses:a  $2.00\n    \
             assets:bank:checking\n",
        ),
        (
            "2026/03.journal",
            "2026-03-05 Pay\n    assets:bank:checking  $100.00\n    income:pay\n\n\
             2026-03-30 Posted later\n    expenses:a  $3.00\n    assets:bank:checking  $-3.00  \
             ; date:2026-04-02\n",
        ),
    ]);
    books
        .finish(&march, "98", &["Pay", "Same day here"])
        .expect("finishes");
    assert!(books.read("books.journal").contains("$0.00  = $98.00"));
    assert!(!books.read("2026/03.journal").contains("outstanding"));
}

#[test]
fn entries_the_app_cannot_edit_can_be_ticked_but_not_marked() {
    let files = [
        (
            "books.journal",
            "include bank.csv\n\n2026-03-31 Fee\n    expenses:fees  $1.00\n    assets:bank:checking\n",
        ),
        ("bank.csv", "2026-03-05,Pay,100.00\n2026-03-06,Shop,-7.00\n"),
        (
            "bank.csv.rules",
            "fields date, description, amount\ncurrency $\naccount1 assets:bank:checking\naccount2 income:pay\n",
        ),
    ];
    let march = ask(CHECKING, "2026-03-31");
    let mut books = Folder::new(&files);
    let session = books.session(&march);
    assert_eq!(session.rows[0].locked, Some(Locked::Csv));
    let error = refused(books.finish(&march, "92", &["Pay", "Shop", "Fee"]));
    assert_eq!(
        error,
        "“Pay” on Mar 5, 2026 can't be changed here: it comes from a CSV file your journal \
         includes"
    );
    // Left off, it needs a tag, whatever the marks setting is.
    let error = refused(books.finish_as(&march, "99", &["Pay", "Fee"], false, PLAIN));
    assert!(error.starts_with("“Shop”"), "{error}");
    assert_eq!(books.editor.text(), files[0].1);
    // With nothing to write on them, it can finish. hledger 1 can't read the
    // include.
    let session = books.session(&march);
    let request = Finish {
        ask: march.clone(),
        reopen: None,
        statement: dec("92"),
        ticked: books.tick(&session, &["Pay", "Shop", "Fee"]),
        revision: session.revision,
        mark_cleared: false,
    };
    finish(&mut books.editor, &request, PLAIN).expect("finishes");
    assert_true(books.editor.journal());
    books.editor.save().expect("saves");
    assert_hledger_accepts(&books.dir.path().join("books.journal"), &["hledger"]);
}

#[test]
fn a_file_outside_the_folder_is_left_alone() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    std::fs::create_dir(dir.path().join("books")).expect("made");
    let shared = "2026-03-05 Shared\n    expenses:a  $5.00\n    assets:bank:checking\n";
    std::fs::write(dir.path().join("shared.journal"), shared).expect("write");
    let main = dir.path().join("books/main.journal");
    std::fs::write(
        &main,
        "include ../shared.journal\n\n2026-03-06 Mine\n    expenses:a  $6.00\n    assets:bank:checking\n",
    )
    .expect("write");
    let mut editor = JournalEditor::open(&main).expect("opens");
    let march = ask(CHECKING, "2026-03-31");
    let session = open(&editor, &march, None).expect("a session");
    assert_eq!(session.rows[0].locked, Some(Locked::OutsideFolder));
    let request = Finish {
        ask: march,
        reopen: None,
        statement: dec("-11"),
        ticked: session.rows.iter().map(|row| row.id.clone()).collect(),
        revision: session.revision,
        mark_cleared: true,
    };
    let error = refused(finish(&mut editor, &request, PLAIN));
    assert!(error.contains("outside your journal's folder"), "{error}");
}

/// `hledger --auto` counts what a rule adds, and plain hledger doesn't. No one
/// figure would pass both.
#[test]
fn a_rule_that_posts_to_the_account_is_refused_only_with_rules_on() {
    let text = format!("= expenses:food\n    (assets:bank:checking)  $1\n\n{MARCH}");
    let march = ask(CHECKING, "2026-03-31");
    let on = Books {
        auto: true,
        sorted: false,
    };
    let mut books = Folder::one(&text);
    let error = refused(books.finish_as(&march, "690", &ON_MARCH, true, on));
    assert!(
        error.contains("your automatic posting rules add to checking"),
        "{error}"
    );
    books.finish(&march, "690", &ON_MARCH).expect("finishes");
    // Rules on other accounts are no matter.
    let text = format!("= expenses:food\n    (budget:food)  *-1\n\n{MARCH}");
    let mut books = Folder::one(&text);
    books
        .finish_as(&march, "690", &ON_MARCH, true, on)
        .expect("finishes");
}

#[test]
fn it_still_passes_once_the_files_are_sorted() {
    // Out of order, and in books that are kept in order.
    let entry = |date: &str, name: &str, amount: &str| {
        format!("{date} {name}\n    expenses:a  ${amount}\n    {CHECKING}\n\n")
    };
    let text = [
        entry("2026-04-04", "Later", "1.00"),
        entry("2026-03-05", "First", "2.00"),
        entry("2026-03-31", "Last", "3.00"),
        entry("2026-03-20", "Middle", "4.00"),
    ]
    .concat();
    let sorted = Books {
        auto: false,
        sorted: true,
    };
    let mut books = Folder::one(&text);
    books
        .finish_as(
            &ask(CHECKING, "2026-03-31"),
            "-5",
            &["First", "Last"],
            true,
            sorted,
        )
        .expect("finishes");
    let files = [books.editor.main().clone()];
    books.editor.sort_sources(&files).expect("sorts");
    books.save();
}

// ---------------------------------------------------------------------------
// Taking it back
// ---------------------------------------------------------------------------

#[test]
fn removing_puts_back_the_waiting_check_and_leaves_the_marks() {
    let mut books = march();
    let march_done = books.read("books.journal");
    books
        .finish_as(
            &ask(CHECKING, "2026-04-30"),
            "386",
            &["Landlord", "Cafe"],
            false,
            PLAIN,
        )
        .expect("finishes");
    let usd = commodity("$");
    let error =
        remove(&mut books.editor, CHECKING, &usd, "2026-03-31", PLAIN).expect_err("not the newest");
    assert!(matches!(error, ReconcileError::NotNewest { .. }), "{error}");
    remove(&mut books.editor, CHECKING, &usd, "2026-04-30", PLAIN).expect("removes");
    books.save();
    assert_eq!(books.read("books.journal"), march_done);
    remove(&mut books.editor, CHECKING, &usd, "2026-03-31", PLAIN).expect("removes");
    books.save();
    let text = books.read("books.journal");
    assert!(!text.contains("outstanding") && !text.contains("Statement balance"));
    assert!(
        text.contains("2026-03-10 * Groceries"),
        "the bank did see it"
    );
    let error =
        remove(&mut books.editor, CHECKING, &usd, "2026-03-31", PLAIN).expect_err("nothing left");
    assert!(
        matches!(error, ReconcileError::NoSuchPeriod { .. }),
        "{error}"
    );
}

/// After an import that recorded only what was reconciled, an older line it
/// left out can still be ticked, and taken back.
#[test]
fn the_statement_after_an_import_that_only_tagged() {
    let text = "\
2026-01-08 Groceries
    expenses:food              $40.00
    assets:bank:checking      $-40.00

2026-01-12 * Cafe
    expenses:food              $10.00
    assets:bank:checking      $-10.00

2026-01-31 * Paycheck
    income:salary           $-1000.00
    assets:bank:checking     $1000.00  ; reconciled:2026-01-31

2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:1000.00, only-tagged:
    assets:bank:checking        $0.00 = $950.00

2026-02-10 Rent
    expenses:rent             $500.00
    assets:bank:checking     $-500.00
";
    let mut books = Folder::one(text);
    let february = ask(CHECKING, "2026-02-28");
    let session = books.session(&february);
    assert_eq!(session.opening, dec("1000"));
    assert_eq!(
        listed(&books, &session),
        [
            ("Groceries".to_string(), Group::Older, false),
            ("Cafe".to_string(), Group::Older, false),
            ("Rent".to_string(), Group::Current, false),
        ]
    );
    books
        .finish_as(&february, "460", &["Groceries", "Rent"], false, PLAIN)
        .expect("finishes");
    let written = books.read("books.journal");
    assert!(written.contains("$-40.00  ; reconciled:2026-02-28\n"));
    assert!(
        !written.contains("outstanding"),
        "the café was never on one"
    );
    remove(
        &mut books.editor,
        CHECKING,
        &commodity("$"),
        "2026-02-28",
        PLAIN,
    )
    .expect("removes");
    books.save();
    assert_eq!(books.read("books.journal"), text);
}

#[test]
fn reopening_shows_it_as_it_was_and_finishing_replaces_it() {
    let mut books = march();
    let done = books.read("books.journal");
    let reopened = ask(CHECKING, "2026-03-31");
    let session = open(&books.editor, &reopened, Some("2026-03-31")).expect("reopens");
    assert_eq!(books.editor.text(), done, "nothing is written");
    let journal = books.editor.journal();
    let shown: Vec<(&str, bool)> = session
        .rows
        .iter()
        .map(|row| {
            (
                journal.transactions[row.position].description.as_str(),
                row.ticked,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("Opening balance", true),
            ("Groceries", true),
            ("Card payment", true),
            ("Landlord", false),
            ("Bank fee", true),
            ("Cafe", false),
        ],
        "found where they are, below the closing entry too"
    );
    // The check had cleared after all, and the statement said so.
    let mut ticked = session.suggested();
    ticked.extend(books.tick(&session, &["Landlord"]));
    let request = Finish {
        ask: reopened,
        reopen: Some("2026-03-31".into()),
        statement: dec("390"),
        ticked,
        revision: session.revision,
        mark_cleared: true,
    };
    finish(&mut books.editor, &request, PLAIN).expect("finishes");
    books.save();
    let text = books.read("books.journal");
    assert_eq!(text.matches("Statement balance").count(), 1);
    assert!(text.contains("statement:390.00") && !text.contains("outstanding"));
}

#[test]
fn an_entry_that_moves_money_is_never_deleted_with_the_statement() {
    let text = "\
2026-03-05 * Deposit  ; reconciled:2026-03-31, statement:5.00
    assets:bank:checking    $5.00 = $5.00
    income:pay
";
    let mut books = Folder::one(text);
    let error = refused(remove(
        &mut books.editor,
        CHECKING,
        &commodity("$"),
        "2026-03-31",
        PLAIN,
    ));
    assert!(
        error.contains("records more than this statement"),
        "{error}"
    );
    assert_eq!(books.editor.text(), text);
}

// ---------------------------------------------------------------------------
// Writing off what is left
// ---------------------------------------------------------------------------

/// Write off what `names` leave between `ask` and `statement`, and save it.
fn write_off(
    books: &mut Folder,
    ask: &Ask,
    reopen: Option<&str>,
    statement: &str,
    names: &[&str],
    against: &str,
) -> Result<(), ReconcileError> {
    let session = open(&books.editor, ask, reopen).expect("a session");
    let request = Adjust {
        ask: ask.clone(),
        reopen: reopen.map(str::to_string),
        statement: dec(statement),
        ticked: books.tick(&session, names),
        revision: session.revision,
        against: against.to_string(),
    };
    let text = books.editor.text();
    let done = adjust(&mut books.editor, &request, PLAIN);
    if done.is_err() {
        assert_eq!(books.editor.text(), text, "a refusal changes nothing");
    }
    done?;
    books.save();
    Ok(())
}

const AGAINST: &str = "equity:balance adjustments";

#[test]
fn a_difference_is_written_off_on_the_statement_s_last_day() {
    let mut books = Folder::one(MARCH);
    let march = ask(CHECKING, "2026-03-31");
    write_off(&mut books, &march, None, "677.66", &ON_MARCH, AGAINST).expect("written");
    assert!(
        books.read("books.journal").contains(
            "2026-03-31 * Balance adjustment\n    assets:bank:checking        $-12.34\n    \
         equity:balance adjustments  $12.34\n"
        ),
        "{}",
        books.read("books.journal")
    );
    let mut names = ON_MARCH.to_vec();
    names.push("Balance adjustment");
    books.finish(&march, "677.66", &names).expect("finishes");
}

#[test]
fn a_statement_after_another_is_written_off_without_reaching_the_first() {
    let mut books = march();
    let before = Arc::clone(books.editor.journal());
    let april = ask(CHECKING, "2026-04-30");
    write_off(&mut books, &april, None, "690.00", &["Cafe"], AGAINST).expect("written");
    let none = affected(&before, books.editor.journal()).expect("adds up");
    assert_eq!(none, []);
    books
        .finish(&april, "690.00", &["Cafe", "Balance adjustment"])
        .expect("finishes");
}

#[test]
fn more_owed_on_a_card_takes_the_books_further_below_zero() {
    let mut books = march();
    let visa = ask("liabilities:visa", "2026-03-31");
    // The card says $-150.00; the books have it $200.00 the other way.
    write_off(
        &mut books,
        &visa,
        None,
        "-150",
        &["Card payment"],
        "expenses:misc",
    )
    .expect("written");
    let text = books.read("books.journal");
    assert!(
        text.contains("    liabilities:visa  $-350.00\n    expenses:misc     $350.00\n"),
        "{text}"
    );
    books
        .finish(&visa, "-150", &["Card payment", "Balance adjustment"])
        .expect("finishes");
}

#[test]
fn a_statement_done_again_is_written_off_without_breaking_the_one_it_replaces() {
    let mut books = march();
    let march = ask(CHECKING, "2026-03-31");
    // Saving checks that both it and hledger still accept the books.
    write_off(
        &mut books,
        &march,
        Some("2026-03-31"),
        "700",
        &ON_MARCH,
        AGAINST,
    )
    .expect("written");
    let session = open(&books.editor, &march, Some("2026-03-31")).expect("opens");
    let mut names = ON_MARCH.to_vec();
    names.push("Balance adjustment");
    let request = Finish {
        ask: march,
        reopen: Some("2026-03-31".to_string()),
        statement: dec("700"),
        ticked: books.tick(&session, &names),
        revision: session.revision,
        mark_cleared: true,
    };
    finish(&mut books.editor, &request, PLAIN).expect("finishes");
    books.save();
    let text = books.read("books.journal");
    assert_eq!(text.matches("statement:").count(), 1, "{text}");
    assert!(text.contains("statement:700.00"), "{text}");
}

#[test]
fn a_balance_the_journal_gives_is_not_written_over() {
    let asserting = |date: &str, balance: &str| {
        format!(
            "{MARCH}\n{date} Checked by hand\n    {CHECKING}    $0.00 = {balance}\n    \
             equity:opening\n"
        )
    };
    let march = ask(CHECKING, "2026-03-31");
    let mut later = Folder::one(&asserting("2026-04-05", "$386.00"));
    let why = refused(write_off(
        &mut later, &march, None, "400", &ON_MARCH, AGAINST,
    ));
    assert_eq!(
        why,
        "nothing was written: the balance your journal gives for checking on Apr 5, 2026 would \
         no longer be right, and hledger would refuse to open it"
    );
    // One of the same day is checked before the adjustment, and still passes.
    let mut that_day = Folder::one(&asserting("2026-03-31", "$390.00"));
    write_off(&mut that_day, &march, None, "400", &ON_MARCH, AGAINST).expect("written");
}

#[test]
fn an_adjustment_that_makes_no_sense_is_refused() {
    let mut books = Folder::one(MARCH);
    let march = ask(CHECKING, "2026-03-31");
    let mut say = |statement: &str, against: &str| {
        refused(write_off(
            &mut books, &march, None, statement, &ON_MARCH, against,
        ))
    };
    assert_eq!(
        say("690", AGAINST),
        "nothing was written: everything matches already"
    );
    assert_eq!(
        say("700", CHECKING),
        "nothing was written: checking is the account you are reconciling, so choose another one"
    );
    assert!(
        say("700", "Assets:Bank:CHECKING").contains("is the account you are reconciling"),
        "a slip in the capitals is no other account"
    );
    assert!(say("700", " ").contains("needs an account"));
    say("700", "two  spaces");
    say("700", "a\n2026-01-01 b");

    let mut books = Folder::one(MARCH);
    books
        .finish(
            &ask("liabilities:visa", "2026-03-31"),
            "200",
            &["Card payment"],
        )
        .expect("finishes");
    assert_eq!(
        refused(write_off(
            &mut books,
            &march,
            None,
            "700",
            &ON_MARCH,
            "liabilities:visa"
        )),
        "nothing was written: visa is already reconciled through Mar 31, 2026, so choose another \
         account"
    );
}

#[test]
fn the_account_offered_is_the_one_these_books_use() {
    let offered = |text: &str| usual_account(Folder::one(text).editor.journal());
    let adjusted = |date: &str, against: &str| {
        format!("{date} * balance Adjustment\n    {CHECKING}    $1.00\n    {against}\n\n")
    };
    assert_eq!(offered(MARCH), AGAINST);
    // The newest by date, and not the account it adjusted.
    assert_eq!(
        offered(&format!(
            "{}{}",
            adjusted("2026-05-01", "expenses:misc"),
            adjusted("2026-02-01", "equity:other")
        )),
        "expenses:misc"
    );
    // A new one is written as the books write theirs.
    assert_eq!(
        offered("account Equity:Balance Adjustments\n"),
        "Equity:Balance Adjustments"
    );
    assert_eq!(
        offered("account Equity:Opening Balances\n"),
        "Equity:Balance Adjustments"
    );
    assert_eq!(
        offered("account Equity:Opening Balances\naccount equity:start\n"),
        AGAINST
    );
}

// ---------------------------------------------------------------------------
// An account in two currencies
// ---------------------------------------------------------------------------

const PAYPAL: &str = "assets:paypal";

fn paypal(commodity: &str, date: &str) -> Ask {
    Ask {
        commodity: self::commodity(commodity),
        ..ask(PAYPAL, date)
    }
}

/// March, reconciled in both, with a fee in euros that isn't on the statement.
fn two_currencies() -> Folder {
    let mut books = Folder::one(
        "2026-03-02 In\n    assets:paypal  $40.00\n    income:a\n\n\
         2026-03-03 In euros\n    assets:paypal  30.00 EUR\n    income:a\n\n\
         2026-03-04 Fee\n    assets:paypal  -2.00 EUR\n    expenses:fees\n",
    );
    books
        .finish(&paypal("EUR", "2026-03-31"), "30", &["In euros"])
        .expect("finishes in euros");
    books
        .finish(&paypal("$", "2026-03-31"), "40", &["In"])
        .expect("finishes in dollars");
    books
}

/// Open a statement again and finish it as it was.
fn again(books: &mut Folder, ask: &Ask, statement: &str) {
    let session = open(&books.editor, ask, Some(&ask.date)).expect("reopens");
    let request = Finish {
        ask: ask.clone(),
        reopen: Some(ask.date.clone()),
        statement: dec(statement),
        ticked: session.suggested(),
        revision: session.revision,
        mark_cleared: true,
    };
    finish(&mut books.editor, &request, PLAIN).expect("finishes again");
    books.save();
}

#[test]
fn reopening_one_currency_leaves_the_other_alone() {
    let mut books = two_currencies();
    let done = books.read("books.journal");
    again(&mut books, &paypal("$", "2026-03-31"), "40");
    assert_eq!(books.read("books.journal"), done);
    again(&mut books, &paypal("EUR", "2026-03-31"), "30");
    assert_eq!(books.states(), [PeriodState::Matches; 2]);

    remove(
        &mut books.editor,
        PAYPAL,
        &commodity("$"),
        "2026-03-31",
        PLAIN,
    )
    .expect("takes back the dollars");
    books.save();
    assert_eq!(books.states(), [PeriodState::Matches]);
    assert!(books.editor.text().contains("; outstanding:2026-03-31"));
}

/// The fee is on April's statement in euros, and April in dollars is redone.
#[test]
fn what_cleared_in_the_other_currency_stays_cleared() {
    let mut books = two_currencies();
    books
        .finish(&paypal("EUR", "2026-04-30"), "28", &["Fee"])
        .expect("finishes in euros");
    books
        .finish(&paypal("$", "2026-04-30"), "40", &[])
        .expect("finishes in dollars");
    let done = books.read("books.journal");
    again(&mut books, &paypal("$", "2026-04-30"), "40");
    assert_eq!(books.read("books.journal"), done);
    remove(
        &mut books.editor,
        PAYPAL,
        &commodity("$"),
        "2026-04-30",
        PLAIN,
    )
    .expect("takes back the dollars");
    books.save();
    assert_eq!(books.states(), [PeriodState::Matches; 3]);
    assert!(books.editor.text().contains("; reconciled:2026-04-30\n"));
}

/// One line that moves both has one tag for both, and both statements left it
/// off.
#[test]
fn a_line_in_both_currencies_keeps_the_tag_the_other_one_needs() {
    let mut books = Folder::one(
        "2026-03-02 In\n    assets:paypal  $40.00\n    income:a\n\n\
         2026-03-03 In euros\n    assets:paypal  30.00 EUR\n    income:a\n\n\
         2026-03-04 Both\n    expenses:a  $1.00\n    expenses:b  2.00 EUR\n    assets:paypal\n",
    );
    let before = books.read("books.journal");
    let (usd, eur) = (paypal("$", "2026-03-15"), paypal("EUR", "2026-03-31"));
    books
        .finish_as(&usd, "40", &["In"], false, PLAIN)
        .expect("dollars");
    books
        .finish_as(&eur, "30", &["In euros"], false, PLAIN)
        .expect("euros");
    again(&mut books, &usd, "40");
    assert_eq!(books.states(), [PeriodState::Matches; 2]);
    // Taken back in the order they were made, and the last leaves nothing.
    remove(&mut books.editor, PAYPAL, &usd.commodity, &usd.date, PLAIN).expect("dollars back");
    books.save();
    assert_eq!(books.states(), [PeriodState::Matches]);
    remove(&mut books.editor, PAYPAL, &eur.commodity, &eur.date, PLAIN).expect("euros back");
    books.save();
    assert_eq!(bare(&books.read("books.journal")), bare(&before));
    assert!(!books.read("books.journal").contains("outstanding"));
}

#[test]
fn an_entry_s_note_on_a_second_line_does_not_keep_its_tag() {
    let mut books = Folder::one(&MARCH.replace(
        "    assets:bank:checking    $-300.00\n",
        "    assets:bank:checking    $-300.00  ; rent\n    ; ask Sam\n",
    ));
    let before = books.read("books.journal");
    let march = ask(CHECKING, "2026-03-31");
    books
        .finish_as(&march, "690.00", &ON_MARCH, false, PLAIN)
        .expect("finishes");
    assert!(
        books
            .read("books.journal")
            .contains("; rent, outstanding:2026-03-31\n    ; ask Sam\n")
    );
    remove(
        &mut books.editor,
        CHECKING,
        &commodity("$"),
        "2026-03-31",
        PLAIN,
    )
    .expect("removes");
    books.save();
    assert_eq!(books.read("books.journal"), before);
}

/// Only what the statement wrote goes with it.
#[test]
fn a_tag_from_somewhere_else_outlives_the_statement() {
    let text = MARCH.replace("; thanks", "; reconciled:2026-03-25");
    let mut books = Folder::one(&text);
    let march = ask(CHECKING, "2026-03-31");
    books
        .finish_as(&march, "690.00", &ON_MARCH, false, PLAIN)
        .expect("finishes");
    remove(
        &mut books.editor,
        CHECKING,
        &commodity("$"),
        "2026-03-31",
        PLAIN,
    )
    .expect("removes");
    books.save();
    assert_eq!(books.read("books.journal"), text);
}

#[test]
fn a_statement_above_a_note_comes_back_out_without_a_trace() {
    for between in ["", "\n"] {
        let text = MARCH.replace(
            "    assets:bank:checking     $-10.00\n\n",
            &format!("    assets:bank:checking     $-10.00\n{between}; April\n; and on\n\n"),
        );
        let mut books = Folder::one(&text);
        books
            .finish_as(
                &ask(CHECKING, "2026-03-31"),
                "690.00",
                &ON_MARCH,
                false,
                PLAIN,
            )
            .expect("finishes");
        remove(
            &mut books.editor,
            CHECKING,
            &commodity("$"),
            "2026-03-31",
            PLAIN,
        )
        .expect("removes");
        assert_eq!(books.editor.text(), text, "{between:?}");
    }
}

/// Inside `apply account` a line can't name the account in full.
#[test]
fn a_file_section_that_renames_accounts_is_said_plainly() {
    let mut books = Folder::one(
        "apply account home\n\n2026-03-02 In\n    bank  $40.00\n    income\n\n\
         end apply account\n",
    );
    let before = books.editor.text();
    let error = refused(books.finish(&ask("home:bank", "2026-03-31"), "40", &["In"]));
    assert_eq!(
        error,
        "nothing was written: “In” on Mar 2, 2026 is in a part of your file that starts with \
         `apply account`, and Ledgeline can't record a statement there"
    );
    assert_eq!(books.editor.text(), before);
}

// ---------------------------------------------------------------------------
// Changing a closed period
// ---------------------------------------------------------------------------

fn entry(date: &str, name: &str, amount: &str) -> String {
    format!("\n{date} {name}\n    expenses:misc  ${amount}\n    {CHECKING}\n")
}

/// March and April reconciled, then `more` written in by hand.
fn two_months_and(more: &str) -> Folder {
    let mut books = march();
    books
        .finish(&ask(CHECKING, "2026-04-30"), "686", &["Cafe"])
        .expect("finishes");
    let text = format!("{}{more}", books.read("books.journal"));
    Folder::one(&text)
}

#[test]
fn a_forgotten_check_is_set_aside_and_hledger_reads_the_books_again() {
    let mut books = two_months_and(&entry("2026-03-15", "Forgotten check", "25.00"));
    assert_eq!(books.states(), [PeriodState::Off(dec("-25")); 2]);
    assert_eq!(
        check_balance_assertions(books.editor.journal())
            .expect("adds up")
            .len(),
        2
    );
    let index = books.index("Forgotten check");
    set_aside(&mut books.editor, &[index], PLAIN).expect("set aside");
    books.save();
    let text = books.read("books.journal");
    assert!(
        text.contains("    assets:bank:checking  ; outstanding:2026-03-31\n"),
        "{text}"
    );
    assert!(
        text.contains("statement:690.00\n    assets:bank:checking  $0.00  = $365.00"),
        "{text}"
    );
    assert!(
        text.contains("statement:686.00\n    assets:bank:checking  $0.00  = $361.00"),
        "{text}"
    );
}

#[test]
fn setting_aside_the_wrong_entry_is_refused() {
    let more = entry("2026-03-15", "Forgotten check", "25.00");
    let mut books = two_months_and(&more);
    let before = books.editor.text();
    // It was there when March was reconciled.
    let index = books.index("Groceries");
    let error = refused(set_aside(&mut books.editor, &[index], PLAIN));
    assert!(
        error.contains("would still be off by $75.00, so something else changed too"),
        "{error}"
    );
    let index = books.index("Far away");
    let error = refused(set_aside(&mut books.editor, &[index], PLAIN));
    assert!(error.contains("none of these entries"), "{error}");
    assert_eq!(books.editor.text(), before);
    // Two came in: one is not enough, both are.
    let mut books = two_months_and(&format!("{more}{}", entry("2026-03-16", "Another", "5.00")));
    let (one, two) = (books.index("Forgotten check"), books.index("Another"));
    refused(set_aside(&mut books.editor, &[one], PLAIN));
    set_aside(&mut books.editor, &[one, two], PLAIN).expect("both");
    books.save();
}

#[test]
fn one_from_a_later_month_leaves_the_earlier_ones() {
    let mut books = two_months_and(&entry("2026-04-15", "April check", "25.00"));
    let index = books.index("April check");
    set_aside(&mut books.editor, &[index], PLAIN).expect("set aside");
    books.save();
    let text = books.read("books.journal");
    assert!(text.contains("outstanding:2026-04-30"));
    assert!(
        text.contains("= $390.00") && text.contains("= $361.00"),
        "{text}"
    );
}

/// hledger's check stops at the closing entry, so only later ones are off.
#[test]
fn one_of_the_same_day_moves_only_the_balances_it_reached() {
    let mut books = two_months_and(&entry("2026-03-31", "Same day", "25.00"));
    let index = books.index("Same day");
    set_aside(&mut books.editor, &[index], PLAIN).expect("set aside");
    books.save();
    let text = books.read("books.journal");
    assert!(
        text.contains("= $390.00") && text.contains("= $361.00"),
        "{text}"
    );
}

fn change(
    books: &Folder,
    edit: impl FnOnce(&mut JournalEditor) -> Touched,
) -> (JournalEditor, Arc<Journal>, Touched) {
    let before = Arc::clone(books.editor.journal());
    let mut editor = books.editor.clone();
    let touched = edit(&mut editor);
    (editor, before, touched)
}

fn setting(books: &Folder, name: &str, op: EditOp) -> (JournalEditor, Arc<Journal>, Touched) {
    let index = books.index(name);
    let at = index.0 as usize - 1;
    change(books, |editor| {
        let fingerprint = editor.transaction_fingerprint(index).expect("exists");
        editor
            .apply_batch(&[(index, fingerprint, vec![op])])
            .expect("edits");
        Touched {
            old: Some(at),
            new: Some(at),
        }
    })
}

#[test]
fn only_what_moves_a_reconciled_balance_is_asked_about() {
    let books = two_months_and("");
    let asked = |(editor, before, _): (JournalEditor, Arc<Journal>, Touched)| {
        affected(&before, editor.journal()).expect("adds up")
    };
    let quiet = [
        (
            "Groceries",
            EditOp::SetPostingAccount {
                posting: 0,
                account: "expenses:home".into(),
            },
        ),
        ("Groceries", EditOp::SetDescription("Grocer".into())),
        ("Groceries", EditOp::SetStatus(Status::Unmarked)),
        ("Groceries", EditOp::SetDate("2026-03-12".into())),
        ("Far away", EditOp::SetDate("2026-05-03".into())),
    ];
    for (name, op) in quiet {
        assert_eq!(asked(setting(&books, name, op.clone())), [], "{op:?}");
    }
    // Out of March and into April: both statements would be wrong, and the
    // first is named.
    let moved = asked(setting(
        &books,
        "Groceries",
        EditOp::SetDate("2026-04-12".into()),
    ));
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].date, "2026-03-31");
    assert_eq!(moved[0].statement, dec("100"));
    assert_eq!(moved[0].book, dec("100"));
    // To another account.
    let moved = asked(setting(
        &books,
        "Groceries",
        EditOp::SetPostingAccount {
            posting: 1,
            account: "assets:cash".into(),
        },
    ));
    assert_eq!(moved[0].statement, dec("100"));
    // A check that is still out isn't on any statement.
    let moved = asked(setting(
        &books,
        "Landlord",
        EditOp::SetDate("2026-05-12".into()),
    ));
    assert_eq!(
        (moved[0].statement, moved[0].book),
        (Dec::zero(), dec("300"))
    );
    // The figure the statement showed, and nothing else.
    let figure = |value: &str| {
        let op = EditOp::SetTxnTag {
            name: "statement".into(),
            value: Some(value.into()),
        };
        setting(&books, "Statement balance", op)
    };
    let (mut editor, before, touched) = figure("700.00");
    let moved = affected(&before, editor.journal()).expect("adds up");
    assert_eq!(moved.len(), 1);
    assert_eq!(
        (moved[0].statement, moved[0].book, moved[0].removed),
        (dec("-10"), Dec::zero(), false)
    );
    let error = refused(settle(&mut editor, &before, &[touched], PLAIN));
    assert!(
        error.contains("it changes the balance on the checking statement of Mar 31, 2026"),
        "{error}"
    );
    assert!(asked(figure("about 700"))[0].removed);
    let index = books.index("Statement balance");
    let (editor, before, _) = change(&books, |editor| {
        editor.delete_transaction(index).expect("deletes");
        Touched {
            old: Some(index.0 as usize - 1),
            new: None,
        }
    });
    assert!(affected(&before, editor.journal()).expect("adds up")[0].removed);
}

/// What an import is asked about says hledger will refuse the books only when
/// it will.
#[test]
fn the_question_says_what_would_become_of_the_books() {
    let books = two_months_and("");
    assert_eq!(into_reconciled(&[]), None);
    let asked = |(editor, before, _): (JournalEditor, Arc<Journal>, Touched)| {
        let affected =
            affected_by_import(&before, editor.journal(), &Restated::new()).expect("adds up");
        into_reconciled(&affected).expect("a question")
    };
    let to_may = || EditOp::SetDate("2026-05-12".into());
    assert_eq!(
        asked(setting(&books, "Groceries", to_may())),
        "This changes entries in a period you have already reconciled: checking through Mar 31, \
         2026, and hledger won't read the journal until you have put it right."
    );
    let figure = EditOp::SetTxnTag {
        name: "statement".into(),
        value: Some("700.00".into()),
    };
    let question = asked(setting(&books, "Statement balance", figure));
    assert!(
        question.contains("it won't match its statement"),
        "{question}"
    );

    // Corrected, the books read. A statement an import worked out is put right
    // whole, so there is nothing to ask.
    let imported = Folder::one(
        &books
            .editor
            .text()
            .replace("assert:, reconciled:", "assert:, from-import:, reconciled:"),
    );
    let kept = |(mut editor, before, touched): (JournalEditor, Arc<Journal>, Touched)| {
        let standing = Standing::of(&before).expect("adds up");
        standing.keep(&mut editor).expect("corrected");
        assert_eq!(check_balance_assertions(editor.journal()), Ok(Vec::new()));
        (editor, before, touched)
    };
    let question = asked(kept(setting(&books, "Groceries", to_may())));
    assert!(
        question.contains("it won't match its statement"),
        "{question}"
    );
    let (editor, before, _) = kept(setting(&imported, "Groceries", to_may()));
    assert_true(editor.journal());
    let affected =
        affected_by_import(&before, editor.journal(), &Restated::new()).expect("adds up");
    assert_eq!(affected, []);
}

/// A balance check that failed and passes now is no reason to ask, though the
/// statement stays off by what it was.
#[test]
fn a_check_that_starts_to_pass_is_nothing_to_ask_about() {
    let books = |more: &str| {
        Folder::one(&format!(
            "2026-01-01 Open\n    assets:checking  $100.00\n    equity:opening\n{more}\n\
             2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, statement:150.00\n    \
             assets:checking  $0.00 = $120.00\n"
        ))
    };
    let (before, after) = (
        books(""),
        books("\n2026-01-10 Shop\n    assets:checking  $20.00  ; outstanding:2026-01-31\n    x\n"),
    );
    let (before, after) = (before.editor.journal(), after.editor.journal());
    let found = affected_by_import(before, after, &Restated::new()).expect("adds up");
    assert_eq!(found, []);
    assert_eq!(affected(before, after).expect("adds up"), []);
}

#[test]
fn a_change_is_settled_when_no_statement_has_to_change() {
    let books = two_months_and("");
    // Dated into March: it wasn't on that statement.
    let (mut editor, before, touched) =
        setting(&books, "Far away", EditOp::SetDate("2026-03-12".into()));
    settle(&mut editor, &before, &[touched], PLAIN).expect("settles");
    assert_true(editor.journal());
    assert!(
        editor.text().contains("$-4.00  ; outstanding:2026-03-31"),
        "{}",
        editor.text()
    );
    // The check still out moves to May: the statements never had it.
    let (mut editor, before, touched) =
        setting(&books, "Landlord", EditOp::SetDate("2026-05-12".into()));
    settle(&mut editor, &before, &[touched], PLAIN).expect("settles");
    assert_true(editor.journal());
    assert!(editor.text().contains("= $690.00"), "{}", editor.text());
}

/// The figure is what is wrong, so nothing else a person wrote is changed.
#[test]
fn correcting_a_balance_changes_only_its_figure() {
    for (date, wrote, reads) in [
        ("2026/03/31", "$1,110,945.00", "$1,110,940.00"),
        ("2026-03-31", "$ 1,110,945", "$ 1,110,940"),
        ("2026-3-31", "$1110945", "$1110940"),
    ] {
        let closing = |figure: &str| {
            format!(
                "{date} * Statement balance ; assert:, reconciled:2026-03-31, statement:1110945\n\
                 \tassets:bank:checking      $0   =  {figure}   ; seen on paper\n"
            )
        };
        let books = Folder::one(&format!(
            "2026-03-01 Opening\n    assets:bank:checking  $1110945.00\n    equity:opening\n\n{}\n\
             2026-04-02 Late\n    assets:bank:checking  $-5.00\n    expenses:food\n",
            closing(wrote)
        ));
        let to_march = EditOp::SetDate("2026-03-12".into());
        let (mut editor, before, touched) = setting(&books, "Late", to_march);
        settle(&mut editor, &before, &[touched], PLAIN).expect("settles");
        assert_true(editor.journal());
        let text = editor.text();
        assert!(text.contains(&closing(reads)), "{text}");
    }
}

/// However the figure is written, it can be corrected.
#[test]
fn a_balance_is_corrected_whatever_marks_its_digits_are_grouped_with() {
    for (directive, wrote, reads) in [
        ("", "1'000.00 CHF", "995.00 CHF"),
        ("commodity 1'000.00 CHF\n\n", "1'000.00 CHF", "995.00 CHF"),
        ("", "1_000.00 CHF", "995.00 CHF"),
        ("", "1\u{a0}000.00 CHF", "995.00 CHF"),
        ("", "1 000.00 CHF", "995.00 CHF"),
        ("commodity 1.000,00 CHF\n\n", "1.000,00 CHF", "995,00 CHF"),
        ("", "1E3 CHF", "995 CHF"),
        ("decimal-mark ,\n\n", "1000 CHF", "994,5 CHF"),
        ("decimal-mark ,\n\n", "1000 CHF @ $2", "994,5 CHF @ $2"),
    ] {
        let late = if directive.starts_with("decimal") {
            "-5,50"
        } else {
            "-5"
        };
        let books = Folder::one(&format!(
            "{directive}2026-03-01 Opening\n    assets:bank:checking  1000 CHF\n    \
             equity:opening\n\n\
             2026-03-31 * Statement balance  ; assert:, reconciled:2026-03-31, statement:1000\n    \
             assets:bank:checking  0 CHF = {wrote}\n\n\
             2026-04-02 Late\n    assets:bank:checking  {late} CHF\n    expenses:food\n"
        ));
        let to_march = EditOp::SetDate("2026-03-12".into());
        let (mut editor, before, touched) = setting(&books, "Late", to_march);
        settle(&mut editor, &before, &[touched], PLAIN).expect(wrote);
        assert_true(editor.journal());
        let text = editor.text();
        assert!(text.contains(&format!("= {reads}\n")), "{text}");
    }
}

#[test]
fn a_change_to_what_was_on_a_statement_is_not_settled() {
    let books = two_months_and("");
    let (mut editor, before, touched) =
        setting(&books, "Groceries", EditOp::SetDate("2026-04-12".into()));
    let unsettled = editor.text();
    let error = refused(settle(&mut editor, &before, &[touched], PLAIN));
    assert!(
        error.contains("it would have changed what is on the checking statement of Mar 31, 2026"),
        "{error}"
    );
    assert_eq!(editor.text(), unsettled);
    for name in ["Groceries", "Statement balance"] {
        let index = books.index(name);
        let (mut editor, before, touched) = change(&books, |editor| {
            editor.delete_transaction(index).expect("deletes");
            Touched {
                old: Some(index.0 as usize - 1),
                new: None,
            }
        });
        refused(settle(&mut editor, &before, &[touched], PLAIN));
    }
}

/// An entry typed into the file makes March fail its check, and one added since
/// is set aside while it does. Whichever way the first is then put right, the
/// balance is the one the books hold.
#[test]
fn a_check_that_failed_for_a_while_can_be_put_right() {
    let typed = entry("2026-03-15", "Typed", "7.00");
    let late = entry("2026-03-16", "Late", "5.00");
    let before = two_months_and(&typed);
    let mut books = two_months_and(&format!("{typed}{late}"));
    let new = books.index("Late").0 as usize - 1;
    let touched = Touched {
        old: None,
        new: Some(new),
    };
    settle(
        &mut books.editor,
        before.editor.journal(),
        &[touched],
        PLAIN,
    )
    .expect("set aside");
    let failing = books.editor.text();
    assert!(failing.contains("= $390.00"), "{failing}");

    let mut aside = Folder::one(&failing);
    let index = aside.index("Typed");
    set_aside(&mut aside.editor, &[index], PLAIN).expect("set aside");
    assert!(aside.editor.text().contains("= $378.00"));
    aside.save();

    let without = |books: &Folder, name: &str| {
        let index = books.index(name);
        let (mut editor, before, touched) = change(books, |editor| {
            editor.delete_transaction(index).expect("deletes");
            Touched {
                old: Some(index.0 as usize - 1),
                new: None,
            }
        });
        settle(&mut editor, &before, &[touched], PLAIN).expect("settles");
        editor
    };
    let deleted = without(&books, "Typed");
    assert!(deleted.text().contains("= $385.00"), "{}", deleted.text());
    assert_true(deleted.journal());

    // The other way round: the one set aside goes first.
    let settled = deleted.text() + &typed;
    let first = Folder::one(&without(&Folder::one(&settled), "Late").text());
    let index = first.index("Typed");
    let mut aside = Folder::one(&first.editor.text());
    set_aside(&mut aside.editor, &[index], PLAIN).expect("set aside");
    aside.save();
    let deleted = without(&first, "Typed");
    assert!(deleted.text().contains("= $390.00"), "{}", deleted.text());
    assert_true(deleted.journal());
}

/// With rules that post to a subaccount, no figure is right both with them and
/// without. That is refused with nobody there as well.
#[test]
fn a_statement_that_rules_add_to_is_not_corrected_unattended_either() {
    let books = "= expenses:x\n    assets:checking:round  $-1.00\n    assets:save  $1.00\n\n\
                 2026-01-01 open\n    assets:checking  $1000.00\n    equity:open\n\n\
                 2026-01-31 * Statement balance  ; assert:, reconciled:2026-01-31, \
                 statement:1000.00\n    assets:checking  $0.00 =* $1000.00\n";
    let late = "\n2026-01-05 late\n    assets:checking  $-12.50\n    expenses:x\n";
    let before = Folder::one(books);
    for unattended in [false, true] {
        let mut after = Folder::one(&format!("{books}{late}"));
        let added = HashSet::from([after.index("late").0 as usize - 1]);
        let rules = Books {
            auto: true,
            sorted: false,
        };
        let error = refused(settle_added(
            &mut after.editor,
            before.editor.journal(),
            &added,
            unattended,
            rules,
        ));
        assert!(
            error.contains("your automatic posting rules add to checking"),
            "{error}"
        );
    }
}

/// Changed and settled in books where a balance someone wrote themselves would
/// then fail.
#[test]
fn a_balance_of_ones_own_is_never_moved() {
    let own = format!("\n2026-04-29 My check\n    {CHECKING}  $0 = $386.00\n    equity:x\n");
    let books = two_months_and(&own);
    assert_true(books.editor.journal());
    let (mut editor, before, touched) =
        setting(&books, "Far away", EditOp::SetDate("2026-03-12".into()));
    let error = refused(settle(&mut editor, &before, &[touched], PLAIN));
    assert!(
        error.contains("the balance your journal gives for checking on Apr 29, 2026"),
        "{error}"
    );
}

// ---------------------------------------------------------------------------
// Whatever is ticked
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Line {
    day: u8,
    own_day: Option<u8>,
    cents: i32,
    account: &'static str,
    cleared: bool,
    note: bool,
    elided: bool,
    ticks: [bool; 2],
}

fn line() -> impl Strategy<Value = Line> {
    (
        1u8..=60,
        prop::option::weighted(0.1, 1u8..=60),
        -5_000i32..5_000,
        prop_oneof![4 => Just(CHECKING), 1 => Just("assets:bank:checking:pot"), 1 => Just("assets:cash")],
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<[bool; 2]>(),
    )
        .prop_map(|(day, own_day, cents, account, cleared, note, elided, ticks)| Line {
            day,
            own_day,
            cents,
            account,
            cleared,
            note,
            elided,
            ticks,
        })
}

fn date(day: u8) -> String {
    if day <= 31 {
        format!("2026-01-{day:02}")
    } else {
        format!("2026-02-{:02}", (day - 31).min(28))
    }
}

fn written(lines: &[Line]) -> String {
    let mut text = String::from("; books\n\n");
    for (at, line) in lines.iter().enumerate() {
        let mark = if line.cleared { "* " } else { "" };
        let sign = if line.cents < 0 { "-" } else { "" };
        let cents = line.cents.unsigned_abs();
        let amount = format!("${sign}{}.{:02}", cents / 100, cents % 100);
        let mut comment = Vec::new();
        if line.note {
            comment.push("a note, kept".to_string());
        }
        if let Some(day) = line.own_day {
            comment.push(format!("date:{}", date(day)));
        }
        let comment = if comment.is_empty() {
            String::new()
        } else {
            format!("  ; {}", comment.join(", "))
        };
        let other = if line.elided { "" } else { "  $0.00" };
        text += &format!("{} {mark}Entry {at}\n", date(line.day));
        if line.elided {
            text += &format!(
                "    {}  {amount}{comment}\n    equity:other\n\n",
                line.account
            );
        } else {
            text += &format!(
                "    equity:other\n    {}   {amount}{comment}\n    equity:zero{other}\n\n",
                line.account
            );
        }
    }
    text
}

/// `text` without anything reconciling writes.
fn bare(text: &str) -> String {
    let mut out = String::new();
    let mut skip = 0;
    for line in text.lines() {
        if line.contains("Statement balance") {
            skip = 3;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let (body, comment) = line.split_once(';').unwrap_or((line, ""));
        let comment: Vec<&str> = comment
            .split(',')
            .map(str::trim)
            .filter(|part| !part.starts_with("outstanding:") && !part.starts_with("reconciled:"))
            .filter(|part| !part.is_empty())
            .collect();
        let body = body.replacen("* ", "", 1);
        out += &format!("{}|{}\n", body.trim_end(), comment.join(", "));
    }
    out.trim_end_matches(['|', '\n']).to_string()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Two statements, whatever is ticked: each matches when finished, the
    /// first still does after the second, nothing else in the file moves, and
    /// removing both gives back the file (less the marks).
    #[test]
    fn finishing_is_true_and_removing_restores(
        lines in prop::collection::vec(line(), 1..14),
        mark in any::<bool>(),
        inclusive in any::<bool>(),
    ) {
        let text = written(&lines);
        let mut editor = JournalEditor::from_text("/reconcile/books.journal", &text).expect("parses");
        let mut closed = Vec::new();
        for (month, day) in ["2026-01-31", "2026-02-28"].into_iter().enumerate() {
            let wanted = Ask { inclusive: Some(inclusive), ..ask(CHECKING, day) };
            let session = match open(&editor, &wanted, None) {
                Err(ReconcileError::Empty { .. }) => continue,
                session => session.expect("a session"),
            };
            let ticked: HashSet<String> = session
                .rows
                .iter()
                .filter(|row| row.group != Group::After)
                .filter(|row| {
                    let name = &editor.journal().transactions[row.position].description;
                    let at: usize = name.trim_start_matches("Entry ").parse().expect("numbered");
                    lines[at].ticks[month]
                })
                .map(|row| row.id.clone())
                .collect();
            let short = session.difference(Dec::zero(), &ticked).expect("adds up");
            let statement = Dec::zero().sub(short).expect("negated");
            let request = Finish {
                ask: wanted,
                reopen: None,
                statement,
                ticked: ticked.clone(),
                revision: session.revision.clone(),
                mark_cleared: mark,
            };
            let before = editor.text();
            match finish(&mut editor, &request, PLAIN) {
                Ok(done) => {
                    prop_assert_eq!(done.ticked, ticked.len());
                    assert_true(editor.journal());
                    // What was ticked is what the rule reads back.
                    let next = open(&editor, &ask(CHECKING, "2026-12-31"), None).expect("next");
                    prop_assert_eq!(next.opening, statement);
                    closed.push((day, before));
                }
                // No place where the balance would be the day's.
                Err(ReconcileError::Refused(_)) => prop_assert_eq!(editor.text(), before),
                Err(error) => panic!("{error}\n{text}"),
            }
            prop_assert_eq!(bare(&editor.text()), bare(&text));
        }
        while let Some((day, before)) = closed.pop() {
            remove(&mut editor, CHECKING, &commodity("$"), day, PLAIN).expect("removes");
            if mark {
                prop_assert_eq!(bare(&editor.text()), bare(&before));
            } else {
                // But for a blank line at the very end.
                let end = |text: &str| text.trim_end().to_string();
                prop_assert_eq!(end(&editor.text()), end(&before));
            }
        }
    }

    /// Two currencies in one account, closed on days of their own. Finishing
    /// one again as it was, or taking it back, leaves the other's statements
    /// saying what they said.
    #[test]
    fn one_currency_s_statements_never_touch_the_other_s(
        lines in prop::collection::vec(
            (1u8..=60, 1i32..5_000, 0u8..3, any::<[bool; 2]>()),
            1..12,
        ),
        order in any::<bool>(),
    ) {
        let mut text = String::new();
        for (at, (day, cents, which, _)) in lines.iter().enumerate() {
            let money = format!("{}.{:02}", cents / 100, cents % 100);
            let (usd, eur) = (format!("    income:a  ${money}\n"), format!("    income:b  {money} EUR\n"));
            let from = match which {
                0 => usd,
                1 => eur,
                _ => usd + &eur,
            };
            text += &format!("{} Entry {at}\n{from}    {PAYPAL}\n\n", date(*day));
        }
        let mut editor = JournalEditor::from_text("/reconcile/books.journal", &text).expect("parses");
        let mut days = [("$", "2026-01-31"), ("EUR", "2026-01-31"), ("$", "2026-02-28"), ("EUR", "2026-02-28")];
        if order {
            days.reverse();
            days.sort_by_key(|(_, day)| *day);
        }
        let mut closed: Vec<(Ask, Dec)> = Vec::new();
        for (month, (symbol, day)) in days.into_iter().enumerate() {
            let wanted = paypal(symbol, day);
            let session = match open(&editor, &wanted, None) {
                Err(ReconcileError::Empty { .. }) => continue,
                session => session.expect("a session"),
            };
            let ticked: HashSet<String> = session
                .rows
                .iter()
                .filter(|row| row.group != Group::After)
                .filter(|row| {
                    let name = &editor.journal().transactions[row.position].description;
                    let at: usize = name.trim_start_matches("Entry ").parse().expect("numbered");
                    lines[at].3[month / 2]
                })
                .map(|row| row.id.clone())
                .collect();
            let short = session.difference(Dec::zero(), &ticked).expect("adds up");
            let statement = Dec::zero().sub(short).expect("negated");
            let request = Finish {
                ask: wanted.clone(),
                reopen: None,
                statement,
                ticked,
                revision: session.revision,
                mark_cleared: false,
            };
            match finish(&mut editor, &request, PLAIN) {
                Ok(_) => closed.push((wanted, statement)),
                Err(ReconcileError::Refused(_)) => {}
                Err(error) => panic!("{error}\n{text}"),
            }
            assert_true(editor.journal());
        }
        for (wanted, statement) in closed.iter().rev() {
            // Every statement is there and right, less those taken back.
            let session = match open(&editor, wanted, Some(&wanted.date)) {
                Ok(session) => session,
                Err(error) => panic!("{error}\n{}", editor.text()),
            };
            let count = states(editor.journal()).len();
            let request = Finish {
                ask: wanted.clone(),
                reopen: Some(wanted.date.clone()),
                statement: *statement,
                ticked: session.suggested(),
                revision: session.revision,
                mark_cleared: false,
            };
            finish(&mut editor, &request, PLAIN).expect("finishes as it was");
            assert_true(editor.journal());
            prop_assert_eq!(states(editor.journal()).len(), count);
            remove(&mut editor, PAYPAL, &wanted.commodity, &wanted.date, PLAIN).expect("removes");
            assert_true(editor.journal());
            prop_assert_eq!(states(editor.journal()).len(), count - 1);
        }
    }
}
