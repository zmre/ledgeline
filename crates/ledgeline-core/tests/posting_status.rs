//! Clearing one side of an entry: where the mark goes, that nothing else on
//! the file moves, and that hledger reads what was asked for.
//!
//! With `LEDGELINE_HLEDGER_IMPORT_CHECK=1` each result is also read by
//! `hledger`, and by `hledger1` when there is one.

use ledgeline_core::edit::{EditError, EditOp, JournalEditor};
use ledgeline_core::model::{Status, Tindex, Transaction};
use proptest::prelude::*;
use std::process::Command;

use Status::{Cleared, Pending, Unmarked};

fn try_set(text: &str, ops: &[(usize, Status)]) -> Result<String, EditError> {
    let mut editor = JournalEditor::from_text("/ledgeline-status/inline.journal", text)?;
    let fingerprint = editor.transaction_fingerprint(Tindex(1)).expect("exists");
    let ops = ops
        .iter()
        .map(|&(posting, status)| EditOp::SetPostingStatus { posting, status })
        .collect();
    editor.apply_batch(&[(Tindex(1), fingerprint, ops)])?;
    Ok(editor.text())
}

fn set(text: &str, posting: usize, status: Status) -> String {
    let after = try_set(text, &[(posting, status)]).expect("the status is set");
    assert_hledger_agrees(&after);
    after
}

/// What hledger counts each posting of `txn` as.
fn statuses(txn: &Transaction) -> Vec<Status> {
    txn.postings
        .iter()
        .map(|posting| match posting.status {
            Unmarked => txn.status,
            own => own,
        })
        .collect()
}

/// hledger's `-U`, `-P` and `-C` each list exactly the postings whose status
/// we say is that one.
fn assert_hledger_agrees(text: &str) {
    if std::env::var_os("LEDGELINE_HLEDGER_IMPORT_CHECK").is_none() {
        return;
    }
    let journal = ledgeline_core::parse_journal(text, "test.journal").expect("parses");
    let dir = tempfile::tempdir().expect("a folder");
    let file = dir.path().join("test.journal");
    std::fs::write(&file, text).expect("written");
    for hledger in ["hledger", "hledger1"] {
        for (flag, status) in [("-U", Unmarked), ("-P", Pending), ("-C", Cleared)] {
            let output = match Command::new(hledger)
                .args(["-n", "-f"])
                .arg(&file)
                .args(["register", flag, "-O", "csv"])
                .output()
            {
                Ok(output) => output,
                Err(error) if hledger == "hledger1" => {
                    eprintln!("no hledger1 here: {error}");
                    break;
                }
                Err(error) => panic!("{hledger} runs: {error}"),
            };
            assert!(
                output.status.success(),
                "{hledger}: {}\n{text}",
                String::from_utf8_lossy(&output.stderr)
            );
            let listed = String::from_utf8_lossy(&output.stdout)
                .lines()
                .skip(1)
                .count();
            let ours = journal
                .transactions
                .iter()
                .flat_map(statuses)
                .filter(|&s| s == status)
                .count();
            assert_eq!(listed, ours, "{hledger} {flag}\n{text}");
        }
    }
}

const PURCHASE: &str = "\
2026-03-04 (77) Corner Shop  ; receipt kept
    expenses:food   $6.75  ; lunch
    assets:checking
      ; paid by phone

2026-03-05 Other
    expenses:food  $1.00
    assets:checking
";

const TRANSFER: &str = "\
2026-03-04 To savings  ; monthly
    assets:savings      $50.00  ; in
\tassets:checking    $-50.00  ; out
";

fn with(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from}");
    text.replacen(from, to, 1)
}

#[test]
fn an_entry_with_one_side_carries_the_mark_itself() {
    let cleared = with(PURCHASE, "2026-03-04 (77)", "2026-03-04 * (77)");
    assert_eq!(set(PURCHASE, 1, Cleared), cleared);
    assert_eq!(set(&cleared, 1, Unmarked), PURCHASE);
    let pending = with(PURCHASE, "2026-03-04 (77)", "2026-03-04 ! (77)");
    assert_eq!(set(&pending, 1, Cleared), cleared);
}

#[test]
fn each_side_of_a_transfer_is_cleared_on_its_own() {
    let one = with(TRANSFER, "\tassets:checking", "\t* assets:checking");
    assert_eq!(set(TRANSFER, 1, Cleared), one);
    let both = with(TRANSFER, "2026-03-04 To", "2026-03-04 * To");
    assert_eq!(set(&one, 0, Cleared), both);
    // And back, one side at a time.
    assert_eq!(set(&both, 0, Unmarked), one);
    assert_eq!(set(&one, 1, Unmarked), TRANSFER);
}

#[test]
fn a_pending_entry_stays_pending_on_its_other_side() {
    let pending = with(TRANSFER, "2026-03-04 To", "2026-03-04 ! To");
    let mixed = with(&pending, "\tassets:checking", "\t* assets:checking");
    assert_eq!(set(&pending, 1, Cleared), mixed);
    assert_eq!(
        set(&mixed, 0, Cleared),
        with(TRANSFER, "2026-03-04 To", "2026-03-04 * To")
    );
    let out = with(TRANSFER, "    assets:savings", "    ! assets:savings");
    assert_eq!(set(&mixed, 1, Unmarked), out);
}

#[test]
fn a_mark_on_another_line_is_never_taken_off() {
    let text = with(PURCHASE, "    expenses:food   ", "    ! expenses:food   ");
    let after = set(&text, 1, Cleared);
    assert_eq!(after, with(&text, "2026-03-04 (77)", "2026-03-04 * (77)"));
}

#[test]
fn a_status_it_already_has_changes_nothing() {
    for text in [
        with(TRANSFER, "2026-03-04 To", "2026-03-04 *   To"),
        with(TRANSFER, "\tassets:checking", "\t*   assets:checking"),
        with(TRANSFER, "\tassets:checking", "\t*assets:checking"),
    ] {
        assert_eq!(set(&text, 1, Cleared), text);
    }
}

#[test]
fn a_mark_with_odd_spacing_is_replaced_and_removed_whole() {
    let text = with(TRANSFER, "\tassets:checking", "\t*\t assets:checking");
    assert_eq!(
        set(&text, 1, Pending),
        with(TRANSFER, "\tassets:checking", "\t! assets:checking")
    );
    assert_eq!(set(&text, 1, Unmarked), TRANSFER);
}

#[test]
fn accounts_are_sides_by_their_declared_type_not_their_name() {
    let text = "\
account Konto   ; type: A
account Karte   ; type: L
account Essen   ; type: X

2026-03-04 Zahlung
    Karte   $50.00
    Konto
    Essen   $5.00
";
    assert_eq!(
        set(text, 1, Cleared),
        with(text, "    Konto\n", "    * Konto\n")
    );
}

#[test]
fn line_endings_and_everything_else_stay() {
    let crlf = TRANSFER.replace('\n', "\r\n");
    assert_eq!(
        set(&crlf, 1, Cleared),
        with(&crlf, "\tassets:checking", "\t* assets:checking")
    );
}

#[test]
fn virtual_postings_do_not_speak_for_the_entry() {
    let text = "\
2026-03-04 Shop
    expenses:food      $5.00
    assets:checking   $-5.00
    [assets:budget]   $-5.00
    [assets:spent]     $5.00
";
    assert_eq!(
        set(text, 1, Cleared),
        with(text, "2026-03-04 Shop", "2026-03-04 * Shop")
    );
}

#[test]
fn a_posting_the_file_does_not_write_is_refused() {
    assert!(try_set(PURCHASE, &[(2, Cleared)]).is_err());
}

fn status() -> impl Strategy<Value = Status> {
    prop_oneof![Just(Unmarked), Just(Pending), Just(Cleared)]
}

fn mark(status: Status) -> &'static str {
    match status {
        Unmarked => "",
        Pending => "! ",
        Cleared => "* ",
    }
}

proptest! {
    /// The asked posting gets the status, and every other asset or liability
    /// posting keeps the one it had.
    #[test]
    fn only_the_asked_side_changes(
        header in status(),
        own in prop::collection::vec(status(), 4),
        ops in prop::collection::vec((0..4usize, status()), 1..6),
    ) {
        let accounts = ["assets:a", "liabilities:b", "assets:c", "expenses:d"];
        let mut text = format!("2026-03-04 {}Four ways  ; k:v\n", mark(header));
        for (at, account) in accounts.iter().enumerate() {
            text += &format!("    {}{account}  ${}  ; {at}\n", mark(own[at]), [1, 2, 3, -6][at]);
        }
        let mut now = text.clone();
        for (posting, status) in ops {
            let read = |text: &str| {
                let journal = ledgeline_core::parse_journal(text, "t.journal").expect("parses");
                statuses(&journal.transactions[0])
            };
            let before = read(&now);
            now = try_set(&now, &[(posting, status)]).expect("set");
            let after = read(&now);
            prop_assert_eq!(after[posting], status);
            for at in (0..3).filter(|&at| at != posting) {
                prop_assert_eq!(after[at], before[at], "posting {} of\n{}", at, now);
            }
        }
        let bare = |text: &str| text.replace("* ", "").replace("! ", "");
        prop_assert_eq!(bare(&now), bare(&text));
    }
}
