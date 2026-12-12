//! An accrual save writes two files, the journal and the recognition file,
//! and they land together or not at all: a recognition write that fails
//! after the journal landed puts the journal back. When even that fails, a
//! retry of the same document completes the half-landed save instead of
//! booking the document a second time.
//!
//! Failures are injected by a vault that refuses chosen `replace` calls.

use ledgeline_core::Dec;
use ledgeline_core::accrual::RECOGNITION_TAG;
use ledgeline_core::accrual::invoice::{Deferral, Direction, DocumentLine, DocumentSpec, money};
use ledgeline_core::accrual::ops::{Books, OpsError};
use ledgeline_core::accrual::schedule::{Party, PartyKind, Proration, Term};
use ledgeline_core::edit::EditError;
use ledgeline_core::vault::{Entry, MemVault, Revision, Vault, VaultError, VaultPath};
use std::path::Path;
use std::sync::{Arc, Mutex};

const MAIN: &str = "\
; Synthetic books for the save-atomicity tests.
commodity $1,000.00

account assets:bank:checking            ; type: C
account assets:prepaid                  ; type: A, kpi: prepaid
account liabilities:accounts payable    ; type: L, kpi: payable
account expenses:insurance:d-and-o      ; type: X
account equity:opening                  ; type: E

2026-01-01 Opening balance
    assets:bank:checking  $50000.00
    equity:opening
";

/// [`MemVault`], except that `replace` fails while `fail` holds a
/// `(path, nth)` matching it (the `nth`, 1-based, replace of `path` since the
/// last [`Failing::arm`]).
#[derive(Debug)]
struct Failing {
    inner: Arc<MemVault>,
    fail: Mutex<Vec<(String, usize)>>,
    calls: Mutex<Vec<String>>,
}

impl Failing {
    fn arm(&self, fail: &[(&str, usize)]) {
        *self.fail.lock().expect("fail") =
            fail.iter().map(|(p, n)| ((*p).to_string(), *n)).collect();
        self.calls.lock().expect("calls").clear();
    }
}

impl Vault for Failing {
    fn root(&self) -> &Path {
        self.inner.root()
    }
    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.inner.stat(path)
    }
    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        self.inner.list_dir(dir, cap)
    }
    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        self.inner.canonicalize(path)
    }
    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        self.inner.read_prefix(path, max_len)
    }
    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        self.inner.read_pinned(path, cap)
    }
    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        let nth = {
            let mut calls = self.calls.lock().expect("calls");
            calls.push(path.to_string());
            calls.iter().filter(|p| *p == path.as_str()).count()
        };
        if self
            .fail
            .lock()
            .expect("fail")
            .iter()
            .any(|(p, n)| p == path.as_str() && *n == nth)
        {
            return Err(VaultError::PermissionDenied {
                path: path.to_string(),
            });
        }
        self.inner.replace(path, bytes, expected)
    }
    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.inner.write_atomic(path, bytes)
    }
    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.inner.create_new(path, bytes)
    }
    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.inner.create_dir_all(path)
    }
    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.inner.remove_file(path)
    }
}

/// The books, with their recognition file created, over a [`Failing`] vault.
/// Returns the vault, the books and the recognition file's vault path.
fn books() -> (Arc<Failing>, Books, String) {
    let inner = Arc::new(MemVault::new().with_file("books.journal", MAIN));
    let vault = Arc::new(Failing {
        inner,
        fail: Mutex::new(Vec::new()),
        calls: Mutex::new(Vec::new()),
    });
    let dyn_vault: Arc<dyn Vault> = Arc::clone(&vault) as Arc<dyn Vault>;
    let books = Books::open_in(dyn_vault, VaultPath::new("books.journal").expect("path"));
    let rules = books
        .load()
        .expect("loads")
        .create_recognition_file()
        .expect("creates")
        .to_string();
    (vault, books, rules)
}

/// An unnumbered prepaid bill with one deferred line: nothing but the save's
/// own care stops a retry booking it twice.
fn bill(books: &Books) -> DocumentSpec {
    let loaded = books.load().expect("loads");
    let usd = money(loaded.journal(), "$", Dec::new(120_000, 2));
    DocumentSpec {
        direction: Direction::Expense,
        date: "2026-01-01".into(),
        description: "Northwind Insurance".into(),
        number: None,
        party: Some(Party {
            kind: PartyKind::Vendor,
            name: "Northwind Insurance".into(),
        }),
        settlement_account: "liabilities:accounts payable".into(),
        lines: vec![DocumentLine {
            account: "assets:prepaid".into(),
            amount: usd,
            deferral: Some(Deferral {
                target_account: "expenses:insurance:d-and-o".into(),
                service_start: None,
                term: Term::Months(12),
                proration: Proration::Anniversary,
                contract: None,
            }),
            tags: vec![],
        }],
        tags: vec![],
    }
}

fn bookings(text: &str) -> usize {
    text.lines()
        .filter(|line| line.starts_with("2026-01-01 Northwind Insurance"))
        .count()
}

#[test]
fn a_failed_recognition_write_leaves_the_journal_untouched() {
    let (vault, books, rules) = books();
    let spec = bill(&books);
    let rules_before = vault.inner.text(&rules).expect("rules");
    vault.arm(&[(rules.as_str(), 1)]);

    let mut loaded = books.load().expect("loads");
    let result = loaded.write_document(&spec, "2026-01-01", false, None);
    assert!(
        matches!(&result, Err(OpsError::Storage(_))),
        "nothing written, so not RulesNotWritten: {result:?}"
    );
    assert_eq!(
        vault.inner.text("books.journal").as_deref(),
        Some(MAIN),
        "the journal is put back"
    );
    assert_eq!(vault.inner.text(&rules), Some(rules_before));

    // The vault recovers: the same document books once, with its rules.
    vault.arm(&[]);
    let mut loaded = books.load().expect("loads");
    let (txn, plan) = loaded
        .write_document(&spec, "2026-01-01", false, None)
        .expect("a retry saves");
    let journal = vault.inner.text("books.journal").expect("journal");
    assert_eq!(bookings(&journal), 1, "{journal}");
    let id = txn
        .postings
        .iter()
        .find_map(|p| ledgeline_core::accrual::tag_value(&p.tags, RECOGNITION_TAG))
        .expect("a recognition id")
        .to_string();
    assert_eq!(plan.appended.len(), 1);
    assert!(
        vault
            .inner
            .text(&rules)
            .is_some_and(|text| text.contains(&format!("recognition: {id}")))
    );
}

#[test]
fn a_retry_after_a_half_landed_save_books_once() {
    let (vault, books, rules) = books();
    let spec = bill(&books);
    // The rules write fails, and so does putting the journal back (its
    // second replace): the journal holds the bill, the rules don't.
    vault.arm(&[(rules.as_str(), 1), ("books.journal", 2)]);
    let mut loaded = books.load().expect("loads");
    let result = loaded.write_document(&spec, "2026-01-01", false, None);
    match &result {
        Err(OpsError::RulesNotWritten(inner)) => assert!(
            matches!(**inner, OpsError::Edit(EditError::PartiallySaved { .. })),
            "{inner:?}"
        ),
        other => panic!("expected RulesNotWritten, got {other:?}"),
    }
    let half = vault.inner.text("books.journal").expect("journal");
    assert_eq!(bookings(&half), 1, "the journal half landed");
    let orphan = half
        .lines()
        .find_map(|line| line.split("recognition: ").nth(1))
        .map(|rest| {
            rest.split([',', ' '])
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .expect("the bill carries its recognition id");

    // The retry (the vault healthy again) finds the half-landed bill and
    // writes only its rules, under the id the journal already carries.
    vault.arm(&[]);
    let mut loaded = books.load().expect("loads");
    let (txn, plan) = loaded
        .write_document(&spec, "2026-01-01", false, None)
        .expect("the retry completes the save");
    let journal = vault.inner.text("books.journal").expect("journal");
    assert_eq!(journal, half, "the journal is not written again");
    assert_eq!(bookings(&journal), 1);
    assert_eq!(plan.appended.len(), 1);
    assert_eq!(plan.appended[0].id, orphan);
    assert!(
        txn.postings.iter().any(
            |p| ledgeline_core::accrual::tag_value(&p.tags, RECOGNITION_TAG)
                == Some(orphan.as_str())
        )
    );
    let rules_text = vault.inner.text(&rules).expect("rules");
    assert!(
        rules_text.contains(&format!("recognition: {orphan}")),
        "{rules_text}"
    );

    // And once complete, a third send is a new bill (it is unnumbered, and
    // the first one's schedule is whole): it books a second, new entry.
    let mut loaded = books.load().expect("loads");
    loaded
        .write_document(&spec, "2026-01-01", false, None)
        .expect("a new bill");
    assert_eq!(
        bookings(&vault.inner.text("books.journal").expect("journal")),
        2
    );
}

#[test]
fn a_journal_write_that_fails_writes_no_rules() {
    let (vault, books, rules) = books();
    let spec = bill(&books);
    let rules_before = vault.inner.text(&rules).expect("rules");
    vault.arm(&[("books.journal", 1)]);
    let mut loaded = books.load().expect("loads");
    let result = loaded.write_document(&spec, "2026-01-01", false, None);
    assert!(
        matches!(&result, Err(OpsError::Edit(EditError::Io(_)))),
        "{result:?}"
    );
    assert_eq!(vault.inner.text("books.journal").as_deref(), Some(MAIN));
    assert_eq!(vault.inner.text(&rules), Some(rules_before));
}

#[test]
fn a_numbered_retry_completes_the_half_landed_save_rather_than_refusing() {
    let (vault, books, rules) = books();
    let mut spec = bill(&books);
    spec.number = Some("B-101".into());
    vault.arm(&[(rules.as_str(), 1), ("books.journal", 2)]);
    let mut loaded = books.load().expect("loads");
    assert!(matches!(
        loaded.write_document(&spec, "2026-01-01", false, None),
        Err(OpsError::RulesNotWritten(_))
    ));
    let half = vault.inner.text("books.journal").expect("journal");

    vault.arm(&[]);
    let mut loaded = books.load().expect("loads");
    loaded
        .write_document(&spec, "2026-01-01", false, None)
        .expect("completes, not DuplicateDocument");
    assert_eq!(vault.inner.text("books.journal").expect("journal"), half);

    // Complete now, the number is booked: a further send is refused.
    let mut loaded = books.load().expect("loads");
    assert!(matches!(
        loaded.write_document(&spec, "2026-01-01", false, None),
        Err(OpsError::DuplicateDocument(number)) if number == "B-101"
    ));
}

#[test]
fn a_different_document_is_not_taken_for_the_half_landed_one() {
    let (vault, books, rules) = books();
    let spec = bill(&books);
    vault.arm(&[(rules.as_str(), 1), ("books.journal", 2)]);
    let mut loaded = books.load().expect("loads");
    assert!(
        loaded
            .write_document(&spec, "2026-01-01", false, None)
            .is_err()
    );

    // Same date and vendor, another amount: a new booking.
    vault.arm(&[]);
    let mut other = spec.clone();
    other.lines[0].amount = money(
        books.load().expect("loads").journal(),
        "$",
        Dec::new(60_000, 2),
    );
    let mut loaded = books.load().expect("loads");
    loaded
        .write_document(&other, "2026-01-01", false, None)
        .expect("books");
    assert_eq!(
        bookings(&vault.inner.text("books.journal").expect("journal")),
        2
    );
}
