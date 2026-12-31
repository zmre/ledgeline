//! Outside text written into a journal reads back as what was meant: in
//! Ledgeline always, and in real hledger with `LEDGELINE_HLEDGER_WRITER_CHECK=1`
//! (`just hledger-checks`).
//!
//! Every payee, memo and category here is invented.

use ledgeline_core::edit::{EditError, EditOp, InsertPosition, JournalEditor};
use ledgeline_core::journal_text::{account_name, code, comment, description, tag_value};
use ledgeline_core::model::{AccountName, FindingKind, Journal, Status, Tindex, Transaction};
use ledgeline_core::parse_journal;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, TestRunner};
use std::process::Command;

const OPT_IN: &str = "LEDGELINE_HLEDGER_WRITER_CHECK";

/// One imported transaction's text, as its source gave it.
#[derive(Debug, Clone)]
struct Source {
    status: Status,
    payee: String,
    number: String,
    memo: String,
    class: String,
    category: String,
}

impl Default for Source {
    fn default() -> Self {
        Self {
            status: Status::Unmarked,
            payee: String::new(),
            number: String::new(),
            memo: String::new(),
            class: String::new(),
            category: String::new(),
        }
    }
}

impl Source {
    fn payee(payee: &str) -> Self {
        Self {
            payee: payee.into(),
            ..Self::default()
        }
    }

    fn memo(memo: &str) -> Self {
        Self {
            memo: memo.into(),
            ..Self::default()
        }
    }

    fn category(category: &str) -> Self {
        Self {
            category: category.into(),
            ..Self::default()
        }
    }

    fn account(&self) -> String {
        Some(account_name(&format!("expenses:{}", self.category)))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "expenses".into())
    }

    /// The transaction an importer builds from it: the memo leads the
    /// category posting's comment, a tag after it.
    fn transaction(&self) -> Transaction {
        let template = "2026-01-05 x\n    expenses:x  $4.50\n    assets:bank  $-4.50\n";
        let mut txn = journal(template).transactions.remove(0);
        txn.status = self.status;
        txn.description = description(&self.payee);
        txn.code = code(&self.number);
        txn.comment = "id: F1\n".into();
        let posting = &mut txn.postings[0];
        posting.account = AccountName(self.account());
        posting.comment = [
            comment(&self.memo),
            format!("class: {}", tag_value(&self.class)),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
        txn
    }
}

fn journal(text: &str) -> Journal {
    parse_journal(text, "books.journal").expect("the journal parses")
}

fn editor(text: &str) -> JournalEditor {
    JournalEditor::from_text("/ledgeline-text/books.journal", text).expect("the journal parses")
}

fn strict_findings(journal: &Journal) -> Vec<&str> {
    journal
        .findings
        .iter()
        .filter(|finding| finding.kind == FindingKind::Strict)
        .map(|finding| finding.message.as_str())
        .collect()
}

/// The journal text `sources` are written as, one transaction each, and the
/// journal it reads back as.
fn written(sources: &[Source]) -> (String, Journal) {
    let transactions: Vec<Transaction> = sources.iter().map(Source::transaction).collect();
    let mut editor = editor("");
    if let Err(error) = editor.add_transactions(&transactions, InsertPosition::Append) {
        let source = match &error {
            EditError::BulkTransaction { index, .. } => Some(&sources[*index]),
            _ => None,
        };
        panic!("{error}\n{source:?}");
    }
    let text = editor.text();
    let read = journal(&text);
    assert_eq!(strict_findings(&read), [""; 0], "{text}");
    (text, read)
}

/// The one line of `source`'s entry holding `part`, without its indent.
fn line_of(source: &Source, part: &str) -> String {
    let (text, _) = written(std::slice::from_ref(source));
    text.lines()
        .map(str::trim)
        .find(|line| line.contains(part))
        .unwrap_or_else(|| panic!("no line with {part:?}:\n{text}"))
        .to_string()
}

/// `read` must hold exactly what `source` meant.
fn assert_meant(source: &Source, read: &Transaction) {
    assert_eq!(read.date, "2026-01-05", "{source:?}");
    assert_eq!(read.status, source.status, "{source:?}");
    assert_eq!(read.code, code(&source.number), "{source:?}");
    assert_eq!(read.description, description(&source.payee), "{source:?}");
    assert_eq!(read.tags, [("id".into(), "F1".into())], "{source:?}");
    let posting = &read.postings[0];
    assert_eq!(posting.account.0, source.account(), "{source:?}");
    assert_eq!(
        (&posting.date, &posting.date2),
        (&None, &None),
        "{source:?}"
    );
    assert!(
        posting.comment.contains(&comment(&source.memo)),
        "{source:?}"
    );
    assert_eq!(
        own_tags(&posting.tags),
        own_tags(&[("class".into(), tag_value(&source.class))]),
        "{source:?}"
    );
}

/// `tags` without the ones a web address reads as, which are left alone.
fn own_tags(tags: &[(String, String)]) -> Vec<(String, String)> {
    tags.iter()
        .filter(|(_, value)| !value.starts_with("//"))
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// One test per way text went wrong
// ---------------------------------------------------------------------------

#[test]
fn a_payee_that_starts_with_a_bracket_is_not_a_code() {
    let source = Source::payee("(K.17)HARBOR MARKET");
    assert_eq!(
        line_of(&source, "HARBOR"),
        "2026-01-05 () (K.17)HARBOR MARKET  ; id: F1"
    );
    let numbered = Source {
        number: "1041".into(),
        ..source
    };
    assert_eq!(
        line_of(&numbered, "HARBOR"),
        "2026-01-05 (1041) (K.17)HARBOR MARKET  ; id: F1"
    );
}

#[test]
fn a_payee_with_an_unclosed_bracket_is_not_a_code() {
    let source = Source {
        status: Status::Cleared,
        ..Source::payee("(K.17 HARBOR MARKET")
    };
    assert_eq!(
        line_of(&source, "HARBOR"),
        "2026-01-05 * () (K.17 HARBOR MARKET  ; id: F1"
    );
}

#[test]
fn a_payee_that_starts_with_a_mark_has_no_status() {
    assert_eq!(
        line_of(&Source::payee("* HARBOR"), "HARBOR"),
        "2026-01-05 () * HARBOR  ; id: F1"
    );
    assert_eq!(
        line_of(&Source::payee("!HARBOR"), "HARBOR"),
        "2026-01-05 () !HARBOR  ; id: F1"
    );
    // A second mark is the payee's already.
    let source = Source {
        status: Status::Pending,
        ..Source::payee("* HARBOR")
    };
    assert_eq!(
        line_of(&source, "HARBOR"),
        "2026-01-05 ! * HARBOR  ; id: F1"
    );
}

#[test]
fn a_memo_never_dates_its_posting() {
    for (memo, written_as) in [
        ("[12/31]", "; [ 12/31]"),
        ("due [2/30]", "; due [ 2/30]"),
        ("date: Friday", "; date : Friday"),
        ("date2:2026-01-09", "; date2 :2026-01-09"),
        ("date://", "; date ://"),
    ] {
        let line = line_of(&Source::memo(memo), "$4.50  ;");
        assert!(line.contains(written_as), "{memo:?}: {line}");
    }
}

#[test]
fn a_memo_makes_no_tag() {
    let line = line_of(&Source::memo("8841: HARBOR, ref:9"), "$4.50  ;");
    assert!(line.contains("; 8841 : HARBOR, ref :9"), "{line}");
}

/// hledger reads a name's last part, `}` here, and finds no lot in it.
#[test]
fn a_category_with_a_colon_in_its_braces_is_written_as_it_is() {
    for (category, account) in [("{:}", "expenses:{:}"), ("{a:b}", "expenses:{a:b}")] {
        let line = line_of(&Source::category(category), "$4.50");
        assert!(line.starts_with(&format!("{account}  ")), "{line}");
    }
}

/// `://` with no scheme before it is no web address: `;` is written `,`, and
/// what follows a comma would be a tag's name.
#[test]
fn a_memo_with_no_scheme_before_its_slashes_makes_no_tag() {
    for (memo, class, written_as) in [
        (";://:", "", "; , :// :, class:"),
        (
            "N{;://\u{4f65d}date::",
            "d\u{98375}3-1",
            "; N{, ://\u{4f65d}date ::, class: d\u{98375}3-1",
        ),
    ] {
        let source = Source {
            class: class.into(),
            ..Source::memo(memo)
        };
        let (text, read) = written(std::slice::from_ref(&source));
        assert_meant(&source, &read.transactions[0]);
        assert!(text.contains(written_as), "{text}");
    }
}

#[test]
fn a_web_address_in_a_memo_is_left_alone() {
    for memo in [
        "https://shop.example",
        "http://shop.example:8080/basket",
        "see https://shop.example/a:b:c?at=10:30",
        "paid; https://shop.example/x: thanks",
        "git+ssh://shop.example:22/~me",
    ] {
        let line = line_of(&Source::memo(memo), "$4.50  ;");
        assert!(line.contains(&memo.replace(';', ",")), "{memo:?}: {line}");
    }
}

#[test]
fn a_category_with_two_spaces_or_a_semicolon_is_whole() {
    for (category, account) in [
        ("Pets  and garden", "expenses:Pets and garden"),
        ("Tax; state", "expenses:Tax, state"),
    ] {
        let line = line_of(&Source::category(category), "$4.50");
        assert!(line.starts_with(&format!("{account}  ")), "{line}");
    }
}

#[test]
fn a_category_with_an_empty_or_braced_part_is_one_hledger_reads() {
    for (category, account) in [
        ("Food:", "expenses:Food"),
        (":Food::Out", "expenses:Food:Out"),
        ("Food:{x}", "expenses:Food:x"),
        ("Food:{}", "expenses:Food"),
    ] {
        let line = line_of(&Source::category(category), "$4.50");
        assert!(line.starts_with(&format!("{account}  ")), "{line}");
    }
}

// ---------------------------------------------------------------------------
// The read-back guard
// ---------------------------------------------------------------------------

#[test]
fn a_comment_that_would_date_its_posting_is_refused() {
    let mut txn = Source::default().transaction();
    txn.postings[0].comment = "due [12/31]".into();
    let mut editor = editor("");
    let error = editor
        .add_transaction(&txn, InsertPosition::Append)
        .expect_err("refused");
    assert!(
        error.to_string().contains("date") && editor.text().is_empty(),
        "{error}"
    );
    // The same comment, with the date meant.
    txn.postings[0].date = Some("2026-12-31".into());
    editor
        .add_transaction(&txn, InsertPosition::Append)
        .expect("added");
}

#[test]
fn an_account_hledger_refuses_is_not_added() {
    let mut txn = Source::default().transaction();
    txn.postings[0].account = AccountName("expenses:Food:".into());
    let mut editor = editor("");
    let error = editor
        .add_transaction(&txn, InsertPosition::Append)
        .expect_err("refused");
    assert!(error.to_string().contains("empty part"), "{error}");
    assert_eq!(editor.text(), "");
}

#[test]
fn an_account_the_journal_already_has_stays_usable() {
    let mut editor = editor("2026-01-01 x\n    expenses:Food:  $1.00\n    assets:bank\n");
    let mut txn = Source::default().transaction();
    txn.postings[0].account = AccountName("expenses:Food:".into());
    editor
        .add_transaction(&txn, InsertPosition::Append)
        .expect("added");
}

#[test]
fn an_unclosed_code_is_flagged_and_can_be_repaired() {
    let text = "2026-01-05 * (K.17 HARBOR  ; id: F1\n    expenses:x  $4.50\n    assets:bank\n";
    let mut editor = editor(text);
    let findings = strict_findings(editor.journal());
    assert!(
        matches!(findings.as_slice(), [one] if one.contains("\"(K.17 HARBOR\"")),
        "{findings:?}"
    );
    editor
        .set_status(Tindex(1), Status::Pending)
        .expect("still editable");
    assert_eq!(
        editor.text().lines().next(),
        Some("2026-01-05 ! () (K.17 HARBOR  ; id: F1")
    );
    assert_eq!(strict_findings(editor.journal()), [""; 0]);
}

#[test]
fn only_an_unclosed_code_is_flagged() {
    for header in [
        "2026-01-05 (1041) HARBOR",
        "2026-01-05 (a;b) HARBOR",
        "2026-01-05 HARBOR (Y",
        "2026-01-05 *(Y HARBOR",
        "2026-01-05 ; (Y",
        "~ monthly  rent",
        "~ monthly  (a;b) rent",
        "~ monthly  ; note  (a",
    ] {
        let text = format!("{header}\n    expenses:x  $4.50\n    assets:bank\n");
        assert_eq!(strict_findings(&journal(&text)), [""; 0], "{header}");
    }
    let rule = journal("~ monthly  (rent\n    expenses:x  $4.50\n    assets:bank\n");
    assert_eq!(strict_findings(&rule).len(), 1);
}

#[test]
fn a_code_may_hold_a_semicolon_and_header_edits_keep_it() {
    let text = "2026-01-05 (a;b) HARBOR  ; id: F1\n    expenses:x  $4.50\n    assets:bank\n";
    let mut editor = editor(text);
    let txn = &editor.journal().transactions[0];
    assert_eq!(
        (txn.code.as_str(), txn.description.as_str()),
        ("a;b", "HARBOR")
    );
    assert_eq!(txn.comment, "id: F1\n");
    let print = editor.transaction_fingerprint(Tindex(1)).expect("exists");
    let ops = vec![
        EditOp::SetStatus(Status::Cleared),
        EditOp::SetTxnTag {
            name: "trip".into(),
            value: Some("sf".into()),
        },
    ];
    editor
        .apply_batch(&[(Tindex(1), print, ops)])
        .expect("applies");
    assert_eq!(
        editor.text().lines().next(),
        Some("2026-01-05 * (a;b) HARBOR  ; id: F1, trip:sf")
    );
}

// ---------------------------------------------------------------------------
// Any text at all
// ---------------------------------------------------------------------------

/// Text made mostly of what means something in a journal.
fn text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        4 => proptest::sample::select(vec![
            "(", ")", "[", "]", "{", "}", "*", "!", ":", ";", ",", "=", "@", "#", "|", "/", "-",
            ".", " ", "  ", "\t", "\n", "\"", "'", "\\n", "1", "31", "[12/31]", "[2/30]",
            "date:", "date2: ", "id:", "://", "::", "\u{a0}", "\u{85}", "\u{2028}",
        ]).prop_map(str::to_string),
        3 => "[A-Za-z0-9]{1,6}",
        1 => any::<char>().prop_map(String::from),
    ];
    proptest::collection::vec(piece, 0..8).prop_map(|pieces| pieces.concat())
}

fn source() -> impl Strategy<Value = Source> {
    (
        prop_oneof![
            Just(Status::Unmarked),
            Just(Status::Pending),
            Just(Status::Cleared)
        ],
        [text(), text(), text(), text(), text()],
    )
        .prop_map(|(status, [payee, number, memo, class, category])| Source {
            status,
            payee,
            number,
            memo,
            class,
            category,
        })
}

proptest! {
    #![proptest_config(Config { cases: 40, ..Config::default() })]

    #[test]
    fn any_text_reads_back_as_what_was_meant(sources in proptest::collection::vec(source(), 1..12)) {
        let (_, read) = written(&sources);
        prop_assert_eq!(read.transactions.len(), sources.len());
        for (source, txn) in sources.iter().zip(&read.transactions) {
            assert_meant(source, txn);
        }
    }
}

/// `text` as hledger, run on its own, prints it: one object per transaction.
fn hledger_print(text: &str) -> Vec<serde_json::Value> {
    let dir = tempfile::tempdir().expect("scratch dir");
    let file = dir.path().join("books.journal");
    std::fs::write(&file, text).expect("write the journal");
    let hledger = std::env::var("LEDGELINE_HLEDGER").unwrap_or_else(|_| "hledger".into());
    let output = Command::new(hledger)
        .env_remove("LEDGER_FILE")
        .env("LC_ALL", "C.UTF-8")
        .args(["--no-conf", "-f"])
        .arg(&file)
        .args(["print", "-O", "json"])
        .output()
        .expect("hledger runs");
    assert!(
        output.status.success(),
        "hledger refuses the journal:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json")
}

#[test]
fn hledger_reads_any_text_as_ledgeline_does() {
    if std::env::var_os(OPT_IN).is_none() {
        return;
    }
    // One run over many entries: hledger's start-up is what costs.
    let mut runner = TestRunner::deterministic();
    let sources: Vec<Source> = (0..1500)
        .map(|_| source().new_tree(&mut runner).expect("a source").current())
        .collect();
    let (text, read) = written(&sources);
    let printed = hledger_print(&text);
    assert_eq!(printed.len(), sources.len());
    for ((theirs, ours), source) in printed.iter().zip(&read.transactions).zip(&sources) {
        let posting = &theirs["tpostings"][0];
        let tags = |value: &serde_json::Value| -> Vec<(String, String)> {
            serde_json::from_value(value.clone()).expect("tags")
        };
        assert_eq!(theirs["tdescription"], ours.description, "{source:?}");
        assert_eq!(theirs["tcode"], ours.code, "{source:?}");
        assert_eq!(
            theirs["tstatus"],
            format!("{:?}", ours.status),
            "{source:?}"
        );
        assert_eq!(theirs["tdate"], ours.date, "{source:?}");
        assert_eq!(tags(&theirs["ttags"]), ours.tags, "{source:?}");
        assert_eq!(
            posting["paccount"], ours.postings[0].account.0,
            "{source:?}"
        );
        assert_eq!(posting["pdate"], serde_json::Value::Null, "{source:?}");
        assert_eq!(posting["pdate2"], serde_json::Value::Null, "{source:?}");
        assert_eq!(posting["pcomment"], ours.postings[0].comment, "{source:?}");
        // hledger lists a posting's own tags, then its transaction's.
        let own: Vec<_> = tags(&posting["ptags"])
            .into_iter()
            .filter(|(name, _)| name != "id")
            .collect();
        assert_eq!(
            own_tags(&own),
            own_tags(&ours.postings[0].tags),
            "{source:?}"
        );
    }
}
