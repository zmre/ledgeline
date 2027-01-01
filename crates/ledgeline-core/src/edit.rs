//! The journal **write path** — safe, format-preserving edits of the plain-text
//! hledger journal.
//!
//! [`JournalEditor`] holds one text buffer ([`ropey::Rope`] + load-time
//! fingerprint) **per source file** — the main journal plus every `include`d
//! file a transaction was parsed from — keyed by the file's resolved absolute
//! path, together with the parsed [`Journal`]. Edits are addressed through each
//! [`Transaction`]'s own file ([`Transaction::source_file`]) and its
//! `source_span` within that file: a transaction occupies its rope's character
//! range `[line_to_char(span.0.line - 1), line_to_char(span.1.line - 1))` — the
//! header line through the last body line, inclusive of their trailing
//! newlines. Because `source_span` lines are relative to the transaction's own
//! file, editing a transaction that lives in an `include`d file touches only
//! that file's rope and leaves the main journal (and every other include)
//! byte-identical.
//!
//! Those line numbers are resolved through [`Lines`], an **LF-only** index, not
//! through ropey's own line index — see [`Lines`] for why the difference
//! silently destroyed postings (DL-1).
//!
//! Two operations are implemented, proving the two edit patterns:
//! - [`JournalEditor::delete_transaction`] removes a transaction's span (plus a
//!   trailing blank-line separator) and leaves every *other* transaction's
//!   source text byte-identical.
//! - [`JournalEditor::add_transaction`] formats a [`Transaction`] to clean,
//!   valid journal text (see [`format_transaction`]) and inserts it, either at
//!   end-of-file or in date order.
//!
//! # Safety model (data integrity is paramount — this writes real books)
//! - **Reparse-and-verify.** After any mutation the WHOLE journal is re-parsed
//!   through the editor's [`Vault`] with every loaded file overridden by its
//!   rope ([`crate::parse::parse_journal_in`]), resolving `include`s from the EDITED
//!   in-memory ropes (not the stale on-disk copies). The edit is committed only
//!   if it parses cleanly, keeps the expected transaction count, leaves every
//!   OTHER transaction's source text byte-identical, and introduces no
//!   unbalanced transaction anywhere (and, for an add, the new transaction
//!   balances and round-trips). See [`JournalEditor::validate_with`]. On failure
//!   `self` is left untouched.
//! - **External-change guard.** [`JournalEditor::save`] re-reads each file it is
//!   about to write and compares it to that file's load-time [`Revision`],
//!   refusing (with [`EditError::ExternalChange`]) — and writing nothing —
//!   rather than clobbering a file that changed underneath it. An unchanged
//!   mtime proves nothing (DL-3); what is consulted is the content hash and the
//!   file's identity (`(dev, ino)` on disk), both pinned at load — from the
//!   very read the parse used, so nothing can change between parse and pin.
//! - **Resolve once, pin.** A symlinked journal is resolved to its real path at
//!   load and edited there; nothing is followed at write time, and a symlink
//!   swapped in since load is refused. See [`crate::pinned`].
//! - **Atomic, conditional write.** `save` writes through [`Vault::replace`],
//!   which on the desktop ([`LocalVault`]) writes each changed file to a temp
//!   file in the same directory, `fsync`s it, and `rename`s it over the target.
//!   The temp file is created exclusively (so a planted symlink cannot capture
//!   the write) and inherits the target's mode and ownership, so saving never
//!   widens the permissions on the user's books. See [`crate::pinned::replace`]
//!   for exactly what does and does not survive the rename.
//! - **Single writer.** Mutations take `&mut self`; the server will wrap the
//!   editor in a `Mutex` in the next increment (no OS-level lock yet).

use crate::decimal::{Dec, DecError};
use crate::edit_wire::infer_style;
use crate::journal_text::empty_code_needed;
use crate::model::{
    AccountName, Amount, AmountStyle, BalanceAssertion, Commodity, CommoditySide, CostKind,
    DigitGroups, FindingKind, Journal, Lot, LotCost, LotNotation, Posting, PostingType, Status,
    Tindex, Transaction,
};
use crate::parse::{
    CsvConversions, DataSource, ParseError, ParsedJournal, check_transaction_balances, parse_tags,
    resolve_source_file, split_account_amount, split_comment, split_header_comment, tag_in_segment,
    tag_name_span,
};
use crate::reconcile::{CheckpointSpec, Checkpoints, checkpoint_entry};
use crate::reports::account_types::is_category;
use crate::reports::{AccountType, account_decls_from, declared_types, resolve_account_type};
use crate::vault::{LocalVault, Revision, Vault, VaultError, VaultPath};
use ropey::Rope;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

mod undo;
pub use undo::{SavedChange, UndoError};

/// Errors produced by the write path.
///
/// Unlike [`ParseError`] this is intentionally not `Clone`/`PartialEq`: it wraps
/// [`std::io::Error`], which is neither.
#[derive(Debug, Error)]
pub enum EditError {
    /// No transaction with the requested [`Tindex`] exists.
    #[error("transaction #{0} not found in the journal")]
    TransactionNotFound(u32),
    /// A posting index was out of range for the addressed transaction.
    #[error("transaction #{txn} has no posting at index {posting}")]
    PostingNotFound {
        /// The addressed transaction's `tindex`.
        txn: u32,
        /// The out-of-range posting index.
        posting: usize,
    },
    /// The journal failed to parse while loading it.
    #[error("failed to parse the journal: {0}")]
    Parse(#[from] ParseError),
    /// The edit would make the journal unparseable, so it was rejected and no
    /// state changed.
    #[error("the edit would make the journal invalid and was rejected: {0}")]
    ParseInvalidAfterEdit(ParseError),
    /// A transaction being added or edited does not balance. The
    /// [`Imbalance`] says by how much, when the check knows.
    #[error("the transaction does not balance{0}")]
    Unbalanced(Imbalance),
    /// A transaction being added is not supported by the formatter/write path
    /// (e.g. a posting carrying multiple commodity amounts).
    #[error("unsupported transaction for add: {0}")]
    Unsupported(String),
    /// The formatted transaction did not re-parse back to the intended one — a
    /// formatting/round-trip guard tripped, so the edit was rejected. The
    /// [`Mismatch`] names the first field that read back differently, when
    /// the guard knows it.
    #[error(
        "the formatted transaction did not round-trip to the intended value{}",
        .0.as_ref().map(|m| format!(": {m}")).unwrap_or_default()
    )]
    RoundTripMismatch(Option<Box<Mismatch>>),
    /// [`JournalEditor::add_transactions`] (the bulk path) rejected one
    /// SPECIFIC input transaction — `index` is its 0-based position in the
    /// slice the caller passed — while every other transaction in the batch
    /// was structurally fine on its own. `source` is the underlying failure
    /// (typically [`EditError::Unbalanced`], [`EditError::Unsupported`], or
    /// [`EditError::RoundTripMismatch`]) exactly as [`add_transaction`]
    /// (singular) would have raised it for that one transaction alone.
    ///
    /// Distinguishing this from a whole-batch failure (every other variant,
    /// when raised by the bulk path) is what lets a caller adding thousands of
    /// rows at once — the QuickBooks Journal import chief among them — name
    /// the ONE row a QuickBooks Trans # or bank row id identifies, rather than
    /// reporting a bare "batch of 4000 failed". A failure that genuinely
    /// cannot be pinned on one input transaction (an unparseable combined
    /// result, or a stray change to a transaction outside the batch) is raised
    /// as a plain (non-`BulkTransaction`) [`EditError`] instead — see
    /// [`JournalEditor::add_transactions`]'s own docs for exactly which
    /// failures are attributable and which are not.
    #[error("transaction {index} of the batch failed: {source}")]
    BulkTransaction {
        /// 0-based index into the slice [`JournalEditor::add_transactions`]
        /// was called with.
        index: usize,
        #[source]
        source: Box<EditError>,
    },
    /// The file on disk changed since it was loaded; `save` refuses to overwrite
    /// it rather than clobber an external edit.
    #[error("the journal file changed on disk since it was loaded; refusing to overwrite")]
    ExternalChange,
    /// A save of several files failed part-way, and putting back the files
    /// it had already written failed too: `files` now hold the new text and
    /// every other file its old one. The only state in which a save has
    /// half-landed, and never reported as "nothing was written".
    #[error(
        "the save was interrupted ({source}) and these files were partially saved: {}. \
         They hold the new text; every other file is unchanged",
        files.join(", ")
    )]
    PartiallySaved {
        /// The files left holding the new text, by vault path.
        files: Vec<String>,
        /// The failure that interrupted the save.
        #[source]
        source: Box<EditError>,
    },
    /// An exact-decimal arithmetic error while checking a balance.
    #[error("decimal error: {0}")]
    Decimal(#[from] DecError),
    /// An I/O error reading or writing the journal file.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// An internal invariant/addressing guard tripped (should not happen for a
    /// well-formed journal); surfaced instead of panicking.
    #[error("internal edit error: {0}")]
    Internal(String),
    /// An automatic write would have touched a file OUTSIDE the main journal's
    /// folder (#157) — one an `include` reached with `..`, an absolute path or
    /// `~`. Only the user's own edit of what such a file holds writes there;
    /// nothing was written. `file` is the file as the journal names it
    /// (`../shared/rules.journal`).
    #[error(
        "{file} is outside the journal folder, and Ledgeline changes a file there only when \
         you edit what it holds; nothing was written"
    )]
    OutsideFolder {
        /// The file, by its spelling relative to the folder.
        file: String,
    },
    /// The entry is made from a row of CSV data an `include` names, so there
    /// is no journal text to change: it is made afresh on every read
    /// ([`Journal::csv_data`]). Nothing ever writes to the data.
    #[error(
        "this entry is made from {file}, CSV data the journal includes, so it can't be changed \
         here; change the data or its rules file instead"
    )]
    FromCsv {
        /// The CSV file, by its place in the journal's folder.
        file: String,
    },
    /// [`JournalEditor::add_checkpoints`] could not show that the balance
    /// check of these accounts' statement entries passes where they would go.
    /// hledger refuses a whole journal over one failing check, so nothing was
    /// changed.
    #[error(
        "a balance check for {} could not be shown to pass, so nothing was written",
        accounts.join(", ")
    )]
    CheckpointRefused {
        /// The accounts, by name.
        accounts: Vec<String>,
    },
    /// [`JournalEditor::edit_lines`] refused one line: it isn't the text the
    /// caller expected, sits inside a transaction or rule, or isn't (or would
    /// not stay) a comment, blank line or account declaration.
    #[error("line {line}: {reason}")]
    LineRefused {
        /// The 1-based line number the caller named.
        line: usize,
        /// Why, in words a person can act on.
        reason: String,
    },
}

/// What a transaction that does not balance is off by, for
/// [`EditError::Unbalanced`]'s message. Empty (the default) when the check
/// could not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Imbalance {
    /// The transaction's date, when the failure was found journal-wide
    /// rather than on the transaction being written.
    pub date: Option<String>,
    /// Each commodity whose postings do not sum to zero, with its sum,
    /// rendered (`$5.00`).
    pub residual: Vec<String>,
    /// How many postings of one balancing group have no amount, when more
    /// than one does (only one can be inferred).
    pub elided: usize,
}

impl std::fmt::Display for Imbalance {
    /// Empty, or `" (…)"` to follow "the transaction does not balance".
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(date) = &self.date {
            write!(f, " (the one dated {date})")?;
        }
        if self.elided > 1 {
            write!(
                f,
                ": {} postings have no amount, and only one per transaction can be inferred",
                self.elided
            )
        } else if self.residual.is_empty() {
            Ok(())
        } else {
            write!(
                f,
                ": its postings sum to {} instead of zero",
                self.residual.join(" and ")
            )
        }
    }
}

/// The first field of a re-parsed transaction that differs from what the
/// edit meant, for [`EditError::RoundTripMismatch`]'s message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// The 0-based posting position, or `None` for the header (and for the
    /// posting count).
    pub posting: Option<usize>,
    /// The field (`amount`, `account`, `description`, …).
    pub field: &'static str,
    /// What the edit meant.
    pub wanted: String,
    /// What the journal read back.
    pub got: String,
}

impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.posting {
            Some(at) => write!(f, "posting {at}'s {}", self.field)?,
            None => write!(f, "the {}", self.field)?,
        }
        write!(
            f,
            " was meant to be {} but reads back as {}",
            self.wanted, self.got
        )
    }
}

impl Mismatch {
    /// `Some` when `want != got`, showing each with `show`.
    fn of<T: PartialEq + ?Sized>(
        posting: Option<usize>,
        field: &'static str,
        want: &T,
        got: &T,
        show: impl Fn(&T) -> String,
    ) -> Option<Box<Self>> {
        Self::unless(want == got, posting, field, want, got, show)
    }

    /// `Some` when `same` is false, showing each with `show`.
    fn unless<T: ?Sized>(
        same: bool,
        posting: Option<usize>,
        field: &'static str,
        want: &T,
        got: &T,
        show: impl Fn(&T) -> String,
    ) -> Option<Box<Self>> {
        (!same).then(|| {
            Box::new(Self {
                posting,
                field,
                wanted: show(want),
                got: show(got),
            })
        })
    }
}

/// Test-only instrumentation: incremented once per whole-journal reparse
/// [`JournalEditor::add_transactions`] (the bulk path) performs, via
/// [`JournalEditor::validate_bulk_with`]. The QuickBooks import's slowness was exactly this
/// count scaling with the batch size (one reparse PER transaction, O(N) of
/// them for a batch of N); the fix's whole point is that this count is 1
/// regardless of N. A wall-clock timing test can be fooled by a fast machine
/// or a slow CI runner; this counter cannot — see the `bulk_reparses_once_*`
/// tests below.
///
/// `#[cfg(test)]`, so it exists only in THIS crate's own unit-test build
/// (visible to the child `tests` module below, which shares its module tree);
/// it is not linked into `ledgeline-core`'s normal build or into the
/// integration tests in `tests/edit.rs`, which prove the same property at the
/// public API through wall-clock timing instead.
#[cfg(test)]
static BULK_REPARSE_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// Test-only instrumentation: every whole-journal reparse an edit performs
// ([`JournalEditor::reparse`]), counted per THREAD so tests running in
// parallel cannot see each other's. [`JournalEditor::apply_batch`]'s whole
// point is that this is one per batch however many transactions it touches.
#[cfg(test)]
thread_local! {
    static REPARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One edit [`JournalEditor::apply_batch`] makes to one transaction.
///
/// Every variant but [`Replace`](Self::Replace) is **surgical**: it rewrites
/// the characters it names on the line they live on and leaves every other
/// byte of the transaction alone, so an elided amount stays elided and a
/// hand-aligned amount column stays aligned. `Replace` re-renders the whole
/// transaction through [`format_transaction`], exactly as
/// [`JournalEditor::replace_transaction`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditOp {
    /// The description, as [`JournalEditor::set_description`] — except that
    /// the header's comment is carried across byte-for-byte rather than
    /// re-rendered.
    SetDescription(String),
    /// The account of the `posting`-th WRITTEN posting, as
    /// [`JournalEditor::set_posting_account`].
    SetPostingAccount {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
        /// The new account name.
        account: String,
    },
    /// Set (`Some`) or remove (`None`) one transaction tag, as
    /// [`JournalEditor::set_txn_tag`].
    SetTxnTag {
        /// The tag name (`reviewed`).
        name: String,
        /// Its new value, or `None` to remove every occurrence.
        value: Option<String>,
    },
    /// The FREE TEXT of the whole transaction comment — the header's
    /// same-line comment and every `;` line above the first posting — keeping
    /// each tag on the line it is on, as [`JournalEditor::set_txn_comment`].
    /// One line of text per line of free text; see that method for exactly
    /// which lines are rewritten, added and removed.
    SetTxnComment(String),
    /// Add `name:value` as one more transaction tag, beside any values the
    /// tag already has (bank sync's "It's a duplicate" records a bank's second
    /// `id:` on the transaction it duplicates). Appended to the header's
    /// same-line comment, or starting one written `"  ; "`. A no-op when that
    /// exact value is already there.
    AddTxnTagValue {
        /// The tag name (`id`).
        name: String,
        /// The value to add.
        value: String,
    },
    /// The header's same-line comment, whole and tags included, as `text`. The
    /// `;` lines under it stay. For a writer that has read the comment and
    /// adds to it; a person's edit is [`Self::SetTxnComment`].
    SetHeaderComment(String),
    /// The primary date, ISO `YYYY-MM-DD`. Only the date token
    /// changes, written in the separator the header already uses (`/`, `.`
    /// or `-`); the secondary date, the rest of the header and every posting
    /// are kept.
    SetDate(String),
    /// Set (`Some`, ISO `YYYY-MM-DD`) or remove (`None`) the secondary date —
    /// the `=DATE2` half of the header's date token.
    SetDate2(Option<String>),
    /// The transaction's clearing status, as [`JournalEditor::set_status`].
    SetStatus(Status),
    /// The status of the `posting`-th WRITTEN posting: what hledger counts it
    /// as, whether the mark is on its line or on the entry.
    ///
    /// Each side of a transfer is cleared by its own bank, so an entry's asset
    /// and liability postings speak for it. When they all come to the same
    /// status, that is the entry's mark and their own are dropped, which also
    /// is the whole story for an entry with one such posting. Otherwise each
    /// that differs from the entry has its own mark. Taking the mark off one
    /// side of a cleared transfer takes it off the entry, and puts it on the
    /// other side.
    SetPostingStatus {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
        /// What its status is to be.
        status: Status,
    },
    /// Set (`Some`) or remove (`None`) the `(CODE)`. A code is what hledger
    /// reads between the parentheses, so it may not hold `)`, nor `;` (which
    /// starts the header comment), nor be empty or padded with spaces.
    SetCode(Option<String>),
    /// The whole comment of the `posting`-th WRITTEN posting — its same-line
    /// comment and the `;` lines under it — written verbatim, tags included.
    /// Line 0 of the text is the same-line comment (empty: none), each later
    /// line one `;` line under the posting. `None` (or only blank lines)
    /// removes all of it.
    SetPostingComment {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
        /// The new comment text, or `None` to remove it.
        comment: Option<String>,
    },
    /// Drop the balance assertion (`=`, `==`, `=*` or `==*` and its amount) of
    /// the `posting`-th WRITTEN posting, keeping its amount — or its elision —
    /// and its comment. A no-op on a posting that asserts nothing.
    RemovePostingAssertion {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
    },
    /// The figure the balance assertion of the `posting`-th WRITTEN posting
    /// gives. Only its digits change: they are grouped, and have as many
    /// decimals, as the ones there.
    SetAssertedQuantity {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
        /// What it is to assert.
        quantity: Dec,
    },
    /// Set (`Some`) or remove (`None`) one tag on the `posting`-th WRITTEN
    /// posting, as [`JournalEditor::set_posting_tag`]: setting rewrites the
    /// first occurrence in place and drops any others, so exactly one value
    /// is left; removing drops every occurrence.
    SetPostingTag {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
        /// The tag name (`match`).
        name: String,
        /// Its new value, or `None` to remove every occurrence.
        value: Option<String>,
    },
    /// Add `name:value` to the `posting`-th WRITTEN posting's same-line
    /// comment, beside any other values of the same tag (the
    /// repeated `nomatch:` tags). A no-op when that exact value is already
    /// there.
    AddPostingTagValue {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
        /// The tag name (`nomatch`).
        name: String,
        /// The value to add.
        value: String,
    },
    /// Remove `name:value` — that exact value only, with its separator — from
    /// the `posting`-th WRITTEN posting's comment. Other values of the same
    /// tag stay byte for byte. A no-op when the value is not there.
    RemovePostingTagValue {
        /// 0-based posting position, counting the postings the file writes.
        posting: usize,
        /// The tag name (`nomatch`).
        name: String,
        /// The value to remove.
        value: String,
    },
    /// A full re-render from this transaction. Must be the entry's FIRST op:
    /// anything before it would be overwritten. Each posting is written as
    /// given: one with no amount is written blank (elided), one with an
    /// amount carries it, whatever the file said before.
    Replace(Box<Transaction>),
    /// A [`Self::Replace`] from a client that states every lot (the SPA's lot
    /// editor): each lot is settled for writing
    /// ([`crate::lot_writer::settle_lots`]: kept as parsed when unchanged,
    /// else written in the least syntax), and none is put back from the old
    /// text, so a lot the client removed stays removed.
    ReplaceWithLots(Box<Transaction>),
    /// Replace the WRITTEN postings `postings` (strictly ascending, at least
    /// one) — each one's line and the `;` lines under it — with `with` (at
    /// least one), rendered as [`format_transaction`] renders postings and
    /// placed where the first of them was. Every other line of the
    /// transaction stays byte for byte, so re-splitting a deposit's income
    /// side never touches its bank leg. Postings after the
    /// replaced ones shift, so it may not follow a posting op in its entry,
    /// and at most one may appear in an entry.
    ReplacePostings {
        /// 0-based posting positions, counting the postings the file writes.
        postings: Vec<usize>,
        /// The postings written in their place.
        with: Vec<Posting>,
    },
    /// The transaction's whole source text, exactly as given — the undo of
    /// an edit that kept the text it replaced. It must be one transaction: a
    /// date line, then only indented lines, no blank line among them; and
    /// the entry's only op. Re-parsed, its written postings must read back
    /// as the text says on its own.
    SetText(String),
}

/// Where [`JournalEditor::add_transaction`] places the new transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertPosition {
    /// Append after the last transaction (end of the **main** file).
    Append,
    /// Place the new transaction next to its chronological neighbors ACROSS all
    /// source files: immediately after the latest existing transaction dated `<=`
    /// the new one (in that predecessor's file, so a per-year/per-month `include`
    /// receives the row), or before the earliest transaction when the new one
    /// precedes them all, or — for an empty journal — appended to the main file.
    DateOrdered,
}

/// A load-time fingerprint used to detect external changes before saving: the
/// content `hash` and `len`, and deliberately nothing else.
///
/// It used to carry the file's mtime as well, and an unchanged mtime was taken
/// as proof of unchanged content. It is not (DL-3) — every mtime-preserving copy
/// tool breaks that inference — so the timestamp is no longer recorded at all
/// rather than left lying around as a tempting shortcut. A mtime-only touch that
/// leaves the bytes identical is likewise not an external change. See
/// [`file_changed_externally`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fingerprint {
    hash: u64,
    len: u64,
}

impl Fingerprint {
    pub fn of_bytes(bytes: &[u8]) -> Self {
        Self {
            hash: fnv1a_64(bytes),
            len: bytes.len() as u64,
        }
    }

    /// Whether two fingerprints describe byte-identical content.
    pub fn content_matches(&self, other: &Self) -> bool {
        self.len == other.len && self.hash == other.hash
    }

    /// An opaque, comparable token a client can hold and echo back to prove it
    /// is editing the bytes it was shown (the rules-file write path uses it as
    /// an `If-Match`).
    ///
    /// Length first, so a truncation stays visible even under an (impossible)
    /// hash collision. The format is not a contract: callers compare tokens for
    /// equality and never parse them.
    pub fn token(&self) -> String {
        format!("{:x}-{:016x}", self.len, self.hash)
    }

    /// The content length in bytes.
    #[must_use]
    pub fn content_len(&self) -> u64 {
        self.len
    }

    /// The FNV-1a 64-bit hash of the content.
    ///
    /// **A stable contract**, unlike [`token`](Self::token)'s format: a host
    /// that must re-check a file outside Rust (the iOS file coordinator's
    /// conditional replace) recomputes it. FNV-1a, 64-bit: start from the
    /// offset basis `0xcbf29ce484222325`; for each byte, XOR it into the
    /// hash, then multiply by the prime `0x100000001b3` modulo 2^64.
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        self.hash
    }
}

/// FNV-1a 64-bit hash — small, dependency-free, and deterministic within a run
/// (all we need: the load-time and pre-save hashes are computed by the same
/// code over the same byte representation).
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Refuse a `main` that a link swapped in at it, or above it, now leads away.
fn resolves_to_itself(vault: &dyn Vault, main: &VaultPath) -> Result<(), EditError> {
    match vault.canonicalize(main) {
        Ok(resolved) if resolved == *main => Ok(()),
        Ok(_) | Err(VaultError::OutsideRoot { .. }) => Err(EditError::ExternalChange),
        Err(error) => Err(storage_error(error)),
    }
}

/// A storage failure while reading or writing the journal, as an [`EditError`].
///
/// [`VaultError::Changed`] is the external-change refusal; everything else keeps
/// its `io::ErrorKind` (a not-downloaded file is `WouldBlock`), because the
/// server answers with a status derived from it.
fn storage_error(error: VaultError) -> EditError {
    match error {
        VaultError::Changed { .. } => EditError::ExternalChange,
        other => EditError::Io(std::io::Error::from(other)),
    }
}

/// One source file's editable buffer: its rope, the load-time [`Revision`] used
/// to detect external changes, and whether the rope has been edited since load
/// (so [`JournalEditor::save`] writes only the files that actually changed).
#[derive(Clone)]
struct FileBuf {
    /// Where to read and write it in the editor's vault. Resolved ONCE, at
    /// load: a symlinked journal is edited through its real path, and nothing
    /// is followed at write time.
    path: VaultPath,
    rope: Rope,
    /// The text as last read or written: what an edit is undone to.
    saved: Rope,
    /// What the file was when its text was read (or last written): content
    /// fingerprint plus identity. [`JournalEditor::save`] refuses to write over
    /// anything else — a swapped-in symlink above all — even when the bytes
    /// match.
    revision: Revision,
    dirty: bool,
}

impl FileBuf {
    fn new(path: VaultPath, text: &str, revision: Revision) -> Self {
        let rope = Rope::from_str(text);
        Self {
            // Shares the rope's text until one of them is edited.
            saved: rope.clone(),
            rope,
            path,
            revision,
            dirty: false,
        }
    }
}

/// One line of a journal file to rewrite or delete, for
/// [`JournalEditor::edit_lines`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEdit {
    /// The 1-based line number, in the file as it is before the edit.
    pub line: usize,
    /// The line's text now, without its line ending. Must match exactly.
    pub expected: String,
    /// The new text (one line, no line ending), or `None` to delete the line.
    pub replacement: Option<String>,
}

/// The only kinds of line [`JournalEditor::edit_lines`] touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LooseLine {
    Blank,
    /// `;`, `#` or `*` in column 1.
    Comment,
    /// `;` or `#` after indentation: belongs to whatever is above it.
    IndentedComment,
    /// `account NAME…` in column 1.
    Account,
}

impl LooseLine {
    fn of(text: &str) -> Option<Self> {
        if text.trim().is_empty() {
            return Some(Self::Blank);
        }
        let indented = text.starts_with([' ', '\t']);
        let trimmed = text.trim_start();
        match (indented, trimmed.chars().next()) {
            (true, Some(';' | '#')) => Some(Self::IndentedComment),
            (false, Some(';' | '#' | '*')) => Some(Self::Comment),
            (false, _)
                if text.strip_prefix("account").is_some_and(|rest| {
                    rest.starts_with([' ', '\t']) && !rest.trim().is_empty()
                }) =>
            {
                Some(Self::Account)
            }
            _ => None,
        }
    }

    /// Whether a line of this kind may be replaced by one of kind `new`.
    fn may_become(self, new: Option<Self>) -> bool {
        match (self, new) {
            (_, None) => false,
            (Self::IndentedComment, Some(new)) => new == Self::IndentedComment,
            (_, Some(new)) => new != Self::IndentedComment,
        }
    }
}

fn refused(line: usize, reason: &str) -> EditError {
    EditError::LineRefused {
        line,
        reason: reason.to_string(),
    }
}

/// A format-preserving editor over a journal that may span several files (a main
/// journal plus any `include`d files). Each distinct source file has its own
/// [`FileBuf`], keyed by the absolute key the parse records for it
/// ([`Transaction::source_file`]); every edit is applied to the rope of the file
/// the addressed transaction actually lives in.
///
/// All storage goes through the editor's [`Vault`]: on the desktop a
/// [`LocalVault`] rooted at the journal's real directory, in tests (and future
/// hosts) anything else.
///
/// `Clone` is cheap — the ropes and the parsed journal are shared until one
/// side edits — so a caller can run a multi-step operation on a copy and keep
/// the original untouched unless the copy's save lands (accrual `ops` on a
/// server's bound editor).
#[derive(Clone)]
pub struct JournalEditor {
    /// Where every file is read from and written to.
    vault: Arc<dyn Vault>,
    /// The main file's place in [`Self::vault`].
    main: VaultPath,
    /// The main journal's `source_name` (the spelling it was opened with),
    /// re-used on every reparse so error locations and the wire's
    /// `sourceName` stay as they were.
    source_name: String,
    /// The resolved key of the main file within [`Self::files`].
    main_key: PathBuf,
    /// One buffer per distinct source file (main + includes-with-transactions),
    /// keyed by resolved absolute path.
    files: HashMap<PathBuf, FileBuf>,
    /// Every file the journal is built from (directive-only includes too), with
    /// the revision of the bytes last read or written. What
    /// [`Self::changed_sources`] compares against.
    sources: Vec<(VaultPath, Option<Revision>)>,
    /// The CSV data and rules files the journal is built from, as read. Never
    /// buffered, so never written.
    data: Vec<DataSource>,
    /// Their conversions, so checking an edit neither reads nor converts them
    /// again.
    conversions: CsvConversions,
    /// Behind an [`Arc`] so a consumer that wants to *hold* the parsed journal —
    /// the server's snapshot, above all — can share this one allocation instead
    /// of deep-cloning it (PERF-1b: the clone was 86 ms and 284 MB at 200k
    /// transactions). Replaced wholesale on every committed edit, so no edit is
    /// ever visible through a previously-handed-out `Arc`.
    journal: Arc<Journal>,
}

/// The books' text for the native `hledger check`, so it can name a
/// posting's or a price's own line: a buffered file's text, edits included,
/// else the vault's bytes of a file the editor only read (one holding only
/// directives, such as prices).
impl crate::hledger_check::Sources for JournalEditor {
    fn text(&self, file: &Path) -> Option<String> {
        if let Some(buffer) = self.files.get(file) {
            return Some(buffer.rope.to_string());
        }
        let path = self.source_path(file)?;
        String::from_utf8(self.vault.read(&path).ok()?).ok()
    }
}

impl JournalEditor {
    /// Open the journal at `path` on the local filesystem: resolve it once to
    /// its real path ([`LocalVault::for_journal`]) and open it there with
    /// [`open_in`](Self::open_in). The journal's `source_name` stays `path` as
    /// given.
    ///
    /// # Errors
    /// [`EditError::Io`] if a file cannot be read, or [`EditError::Parse`] if
    /// the journal does not parse.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, EditError> {
        let path = path.into();
        let (vault, main) = LocalVault::for_journal(&path).map_err(storage_error)?;
        let source_name = path.to_string_lossy().into_owned();
        let main_key = resolve_source_file(&path);
        Self::open_parts(Arc::new(vault), main, main_key, source_name)
    }

    /// Open the journal whose main file is `main` in `vault`: parse it (reading
    /// the main file and every `include` once, through the vault) and keep a rope
    /// and the read's [`Revision`] for each file a transaction came from.
    ///
    /// The revisions are the ones the parse itself read — no file is read a
    /// second time to "pin" it, so nothing can change between the parse and the
    /// pin. The journal's `source_name` is the main file's [`Vault::key`].
    ///
    /// # Errors
    /// [`EditError::Parse`] if the journal cannot be read (a not-downloaded file
    /// included) or does not parse.
    pub fn open_in(vault: Arc<dyn Vault>, main: VaultPath) -> Result<Self, EditError> {
        let main_key = vault.key(&main);
        let source_name = main_key.to_string_lossy().into_owned();
        Self::open_parts(vault, main, main_key, source_name)
    }

    /// [`open_in`](Self::open_in), with the texts in `given` in place of those
    /// files': the journal as it will be once they are written, for finding out
    /// what an edit would do then. A [`save`](Self::save) of one of them is
    /// refused, since it isn't what is on disk.
    ///
    /// # Errors
    /// As [`open_in`](Self::open_in).
    pub fn open_with(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        given: &HashMap<VaultPath, String>,
    ) -> Result<Self, EditError> {
        let main_key = vault.key(&main);
        let source_name = main_key.to_string_lossy().into_owned();
        let parsed = crate::parse::parse_in(&*vault, &main, main_key.clone(), &source_name, given)?;
        let given = given
            .iter()
            .map(|(path, text)| {
                let revision = Revision::of_bytes(text.as_bytes());
                (path.clone(), (text.as_str(), revision))
            })
            .collect();
        Self::load(vault, main, main_key, source_name, parsed, &given)
    }

    fn open_parts(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        main_key: PathBuf,
        source_name: String,
    ) -> Result<Self, EditError> {
        let parsed = crate::parse::parse_in(
            &*vault,
            &main,
            main_key.clone(),
            &source_name,
            &HashMap::new(),
        )?;
        Self::load(vault, main, main_key, source_name, parsed, &HashMap::new())
    }

    /// Re-open this editor's journal from its vault **without resolving it
    /// again**.
    ///
    /// [`open`](Self::open) resolves a symlinked journal to its real path once;
    /// this re-reads that real path and refuses — rather than follows — a
    /// symlink swapped in at it or at any directory above it since. Following
    /// it would re-pin the editor to wherever the link now points, and every
    /// later save would write there. Binding to a different file is `open`'s
    /// job, on a path the user chose.
    ///
    /// # Errors
    /// [`EditError::ExternalChange`] if the main file no longer resolves to
    /// itself; [`EditError::Parse`] if it cannot be read (a symlink at it is
    /// refused) or does not parse.
    pub fn reopen(&self) -> Result<Self, EditError> {
        resolves_to_itself(&*self.vault, &self.main)?;
        Self::open_parts(
            Arc::clone(&self.vault),
            self.main.clone(),
            self.main_key.clone(),
            self.source_name.clone(),
        )
    }

    /// [`reopen`](Self::reopen) for a caller whose editor is gone (a re-read
    /// that failed discards it): the journal `source_name` was opened as, at
    /// `main` in `vault`, refused on the same terms when `main` has become a
    /// link since.
    ///
    /// # Errors
    /// As [`reopen`](Self::reopen).
    pub fn reopen_in(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        source_name: String,
    ) -> Result<Self, EditError> {
        resolves_to_itself(&*vault, &main)?;
        let main_key = vault.key(&main);
        Self::open_parts(vault, main, main_key, source_name)
    }

    /// Build an editor over in-memory `text` for the journal at `path`. The
    /// main file is parsed from `text` rather than read; its `include`s are
    /// read from `path`'s real directory as [`open`](Self::open) reads them.
    ///
    /// The main file's revision is taken from `text`, so a later
    /// [`save`](Self::save) compares against exactly the bytes the caller
    /// supplied (and requires `path` to exist on disk); its identity is
    /// whatever the resolved path holds now, best effort. Useful for in-memory
    /// editing (the server can hold the text already) and for tests.
    ///
    /// # Errors
    /// [`EditError::Parse`] if `text` does not parse.
    pub fn from_text(path: impl Into<PathBuf>, text: &str) -> Result<Self, EditError> {
        let path = path.into();
        let source_name = path.to_string_lossy().into_owned();
        let (vault, main) = crate::parse::vault_for_source_name(&source_name);
        let vault: Arc<dyn Vault> = Arc::from(vault);
        let main_key = resolve_source_file(&path);
        let overrides = HashMap::from([(main.clone(), text.to_string())]);
        let parsed =
            crate::parse::parse_in(&*vault, &main, main_key.clone(), &source_name, &overrides)?;
        // Best effort: the caller's text was not read here, so the identity is
        // whatever the resolved path holds now. `save` still checks the bytes.
        let identity = vault
            .stat(&main)
            .ok()
            .flatten()
            .filter(crate::vault::Entry::is_file)
            .and_then(|entry| entry.identity);
        let main_revision = Revision {
            identity,
            ..Revision::of_bytes(text.as_bytes())
        };
        let given = HashMap::from([(main.clone(), (text, main_revision))]);
        Self::load(vault, main, main_key, source_name, parsed, &given)
    }

    /// Build an editor from a fresh parse. Every file a transaction came from
    /// gets a buffer from the text and revision the parse read it with; the
    /// main file gets one always. `given` has the texts the caller supplied
    /// instead.
    fn load(
        vault: Arc<dyn Vault>,
        main: VaultPath,
        main_key: PathBuf,
        source_name: String,
        parsed: ParsedJournal,
        given: &HashMap<VaultPath, (&str, Revision)>,
    ) -> Result<Self, EditError> {
        let ParsedJournal {
            journal,
            sources,
            data,
            conversions,
        } = parsed;
        let key_of = |path: &VaultPath| {
            if *path == main {
                main_key.clone()
            } else {
                vault.key(path)
            }
        };
        let needed: std::collections::HashSet<&Path> = journal
            .transactions
            .iter()
            .filter(|txn| !journal.is_from_csv(txn))
            .map(|txn| txn.source_file.as_path())
            .chain(std::iter::once(main_key.as_path()))
            .collect();
        let mut files: HashMap<PathBuf, FileBuf> = HashMap::new();
        let mut revisions: Vec<(VaultPath, Option<Revision>)> = Vec::with_capacity(sources.len());
        for source in sources {
            let key = key_of(&source.path);
            let read = match &source.read {
                Some((text, revision)) => Some((text.as_str(), revision.clone())),
                None => given.get(&source.path).cloned(),
            };
            revisions.push((source.path.clone(), read.as_ref().map(|(_, r)| r.clone())));
            if let Some((text, revision)) = read
                && needed.contains(key.as_path())
                && !files.contains_key(&key)
            {
                files.insert(key, FileBuf::new(source.path.clone(), text, revision));
            }
        }
        // Every file a transaction came from was read by the parse, so a miss
        // here is a bug — refuse rather than build an editor that cannot write
        // one of its files.
        if let Some(missing) = needed.iter().find(|key| !files.contains_key(**key)) {
            return Err(EditError::Internal(format!(
                "no text was read for source file {}",
                missing.display()
            )));
        }
        Ok(Self {
            vault,
            main,
            source_name,
            main_key,
            files,
            sources: revisions,
            data,
            conversions,
            journal: Arc::new(journal),
        })
    }

    /// The vault this editor reads and writes through.
    #[must_use]
    pub fn vault(&self) -> &Arc<dyn Vault> {
        &self.vault
    }

    /// The main file's place in [`Self::vault`].
    #[must_use]
    pub fn main(&self) -> &VaultPath {
        &self.main
    }

    /// The source files whose bytes in the vault no longer match what this
    /// editor last read or wrote — the vault-based change check a host with no
    /// file watcher (iOS) polls, and the desktop watcher's own test.
    ///
    /// Content only: a file rewritten with identical bytes, or merely touched,
    /// is not a change (DL-3), and a file that cannot be read (vanished
    /// mid-save, not downloaded) is. A source the editor never read (an
    /// override) always counts as changed. The CSV data and rules files the
    /// journal includes are sources too ([`DataSource::changed`]).
    #[must_use]
    pub fn changed_sources(&self) -> Vec<VaultPath> {
        self.sources
            .iter()
            .filter(|(path, known)| {
                let current = self.vault.read_pinned(path, None).ok().map(|(_, r)| r);
                !matches!(
                    (known, current),
                    (Some(known), Some(now)) if known.fingerprint.content_matches(&now.fingerprint)
                )
            })
            .map(|(path, _)| path.clone())
            .chain(
                self.data
                    .iter()
                    .filter(|data| data.changed(&*self.vault))
                    .map(|data| data.path.clone()),
            )
            .collect()
    }

    /// The data each included rules file's `source` rule names now
    /// ([`DataSource::chosen_now`]), as [`Vault::key`]s: a watcher that knows
    /// only the files already read would miss a newer one.
    #[must_use]
    pub fn chosen_data(&self) -> Vec<PathBuf> {
        self.data
            .iter()
            .filter_map(|data| data.chosen_now(&*self.vault))
            .map(|path| self.vault.key(&path))
            .collect()
    }

    /// Every file the journal is built from, with the content fingerprint of
    /// the bytes this editor last read or wrote (`None` for a source it never
    /// read): what a caller hashes into a "has anything changed since I
    /// looked" token (accrual recognition's generation).
    pub fn source_fingerprints(&self) -> impl Iterator<Item = (&VaultPath, Option<&Fingerprint>)> {
        self.sources
            .iter()
            .map(|(path, known)| (path, known))
            .chain(self.data.iter().map(|data| (&data.path, &data.revision)))
            .map(|(path, known)| (path, known.as_ref().map(|r| &r.fingerprint)))
    }

    /// The main journal file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.main_key
    }

    /// The parsed journal, as of the last committed edit.
    ///
    /// Returned as the shared [`Arc`] rather than a plain `&Journal` so a caller
    /// that needs to keep it (the server publishes it in every snapshot) can
    /// clone the pointer instead of the journal. `&Arc<Journal>` deref-coerces to
    /// `&Journal`, so read-only callers are unaffected.
    #[must_use]
    pub fn journal(&self) -> &Arc<Journal> {
        &self.journal
    }

    /// The current text of the MAIN journal file (materialized from its rope).
    /// Edits to `include`d files are reflected in those files' ropes (and on
    /// disk after [`save`](Self::save)), not here.
    #[must_use]
    pub fn text(&self) -> String {
        self.files
            .get(&self.main_key)
            .map_or_else(String::new, |file| file.rope.to_string())
    }

    /// The number of transactions currently in the journal.
    #[must_use]
    pub fn transaction_count(&self) -> usize {
        self.journal.transactions.len()
    }

    /// The files with an unsaved edit right now — i.e. the files
    /// [`save`](Self::save) would write on the next call, before it clears the
    /// flag.
    ///
    /// For a caller that has to know *which* files a batch of edits touched
    /// before it saves them (the QuickBooks Journal import reports date order
    /// per touched file, and [`InsertPosition::DateOrdered`] does not settle on
    /// a file until [`add_transaction`](Self::add_transaction) has actually
    /// placed the row).
    #[must_use]
    pub fn dirty_files(&self) -> Vec<&Path> {
        self.files
            .iter()
            .filter(|(_, file)| file.dirty)
            .map(|(path, _)| path.as_path())
            .collect()
    }

    /// [`dirty_files`](Self::dirty_files) as their places in
    /// [`vault`](Self::vault) — what a caller that must put a file back after
    /// a later step fails (an import that edits the journal and appends to it
    /// as ONE commit) reads the pre-edit bytes of, before
    /// [`save`](Self::save).
    #[must_use]
    pub fn dirty_sources(&self) -> Vec<VaultPath> {
        self.files
            .values()
            .filter(|file| file.dirty)
            .map(|file| file.path.clone())
            .collect()
    }

    /// Whether `path`, one of this journal's sources, is OUTSIDE the main
    /// journal's own folder (#157): reached by an include with `..`, an
    /// absolute path or `~`, through a link in the folder that leads out, or
    /// (on a phone granted the folder above the books) beside the folder. The
    /// user's own edit of what such a file holds writes through to it;
    /// nothing automatic does — a new transaction is never placed there, a
    /// sort never reorders it, and an automatic writer checks
    /// [`Self::check_within_folder`] before it saves.
    #[must_use]
    pub fn is_outside_folder(&self, path: &VaultPath) -> bool {
        // The main journal IS the folder's, whatever its spelling resolves to.
        if *path == self.main {
            return false;
        }
        path.is_outside()
            || !path.starts_with(&self.main.parent().unwrap_or_default())
            || matches!(self.vault.follow_link_out(path), Ok(Some(_)))
    }

    /// [`Self::is_outside_folder`] for a source key the parse recorded. A key
    /// that names no vault path is treated as outside: refusing is the safe
    /// answer for a write.
    pub(crate) fn key_outside_folder(&self, key: &Path) -> bool {
        key != self.main_key
            && self
                .vault
                .vault_path(key)
                .map_or(true, |path| self.is_outside_folder(&path))
    }

    /// The file transaction `index` lives in, when that file is outside the
    /// main journal's folder ([`Self::is_outside_folder`]) — for an automatic
    /// writer that would rewrite an existing transaction to refuse it by name
    /// before it starts. `None` for a transaction in the folder, or none.
    #[must_use]
    pub fn outside_folder_source(&self, index: Tindex) -> Option<VaultPath> {
        let txn = self
            .journal
            .transactions
            .iter()
            .find(|t| t.index == index)?;
        if !self.key_outside_folder(&txn.source_file) {
            return None;
        }
        Some(
            self.vault
                .vault_path(&txn.source_file)
                .unwrap_or_else(|_| VaultPath::root()),
        )
    }

    /// Refuse ([`EditError::OutsideFolder`]) when any file this editor has
    /// changed is outside the main journal's folder
    /// ([`Self::is_outside_folder`]). What every AUTOMATIC writer — an
    /// import, a posting run, the assistant, lot tracking — asks before it
    /// saves, so nothing it does can reach a shared file outside the books.
    ///
    /// # Errors
    /// [`EditError::OutsideFolder`] naming the first such file.
    pub fn check_within_folder(&self) -> Result<(), EditError> {
        let mut dirty = self.dirty_sources();
        dirty.sort();
        match dirty.into_iter().find(|path| self.is_outside_folder(path)) {
            Some(path) => Err(EditError::OutsideFolder {
                file: path.to_string(),
            }),
            None => Ok(()),
        }
    }

    /// `placement`, unless it lands in a file outside the main journal's
    /// folder — then `body` is appended to the main file instead. A new
    /// transaction is never written into a shared file outside the books,
    /// however close its date neighbours there are.
    fn keep_in_folder(
        &self,
        placement: Placement,
        body: &str,
        judged: &mut HashMap<PathBuf, bool>,
    ) -> Result<Placement, EditError> {
        // Judged once per file for a batch: asking whether a file leads out
        // resolves its links.
        let outside = match judged.get(&placement.file_key) {
            Some(&outside) => outside,
            None => {
                let outside = self.key_outside_folder(&placement.file_key);
                judged.insert(placement.file_key.clone(), outside);
                outside
            }
        };
        if outside {
            self.append_to_main(body)
        } else {
            Ok(placement)
        }
    }

    /// The current in-memory text of the source file at `path`, edits
    /// included, or `None` when the editor holds no buffer for it (a file
    /// that contributes only directives is read, never buffered). For the
    /// assistant's proposals, which diff a staged copy against the books.
    pub fn file_text(&self, path: &VaultPath) -> Option<String> {
        self.files
            .values()
            .find(|file| file.path == *path)
            .map(|file| file.rope.to_string())
    }

    /// The revision of the source file at `path` as last read or written, or
    /// `None` when the editor holds no buffer for it. After a [`save`]
    /// (Self::save), the revision of the bytes just written: what the assistant's
    /// undo checks a file against before restoring it.
    pub fn file_revision(&self, path: &VaultPath) -> Option<&Revision> {
        self.files
            .values()
            .find(|file| file.path == *path)
            .map(|file| &file.revision)
    }

    /// The exact source text of the transaction with `index` (its
    /// `source_span`, excluding any trailing blank line) from its OWN file, or
    /// `None` if there is no such transaction. Handy for byte-identity
    /// assertions.
    #[must_use]
    pub fn transaction_source(&self, index: Tindex) -> Option<String> {
        let txn = self.find_transaction(index)?;
        let rope = self.rope_for(&txn.source_file).ok()?;
        let (start, end) = txn_char_range(&Lines::new(rope), txn).ok()?;
        Some(rope.slice(start..end).to_string())
    }

    /// The transaction with `index` written out afresh by [`format_transaction`]
    /// — every posting rendered, none kept verbatim, blank legs left blank —
    /// spelled as its lines spell it ([`Spelling`]: inside `apply account`
    /// without the prefix, with the account and commodity aliases it was
    /// written with). `Ok(None)` when there is no such transaction.
    ///
    /// What a full re-render of it would write if every posting had changed:
    /// the writers' round-trip tests check it reads back as the same
    /// transaction.
    ///
    /// # Errors
    /// [`EditError::Unsupported`] only if the model and its recorded
    /// `apply account` parent disagree (a posting outside the parent).
    pub fn render_transaction(&self, index: Tindex) -> Result<Option<String>, EditError> {
        let Some(txn) = self.find_transaction(index) else {
            return Ok(None);
        };
        let was = written_postings(txn);
        let written = Transaction {
            postings: was
                .iter()
                .map(|posting| Posting {
                    amounts: if posting.elided {
                        Vec::new()
                    } else {
                        posting.amounts.clone()
                    },
                    ..(*posting).clone()
                })
                .collect(),
            ..txn.clone()
        };
        let written = Spelling::of(txn).transaction(&written, &was)?;
        Ok(Some(format_transaction(&written)))
    }

    fn find_transaction(&self, index: Tindex) -> Option<&Transaction> {
        self.journal.transactions.iter().find(|t| t.index == index)
    }

    /// The rope of the file keyed by `key`, or an internal error if no buffer is
    /// loaded for it (should not happen for a transaction's own `source_file`).
    fn rope_for(&self, key: &Path) -> Result<&Rope, EditError> {
        self.files
            .get(key)
            .map(|file| &file.rope)
            .ok_or_else(|| self.no_buffer(key))
    }

    /// Why there is no buffer for `key`: CSV data never has one.
    fn no_buffer(&self, key: &Path) -> EditError {
        match self.journal.csv_data(key) {
            Some(data) => EditError::FromCsv {
                file: self
                    .vault
                    .vault_path(&data.path)
                    .map_or_else(|_| data.path.display().to_string(), |path| path.to_string()),
            },
            None => EditError::Internal(format!(
                "no loaded buffer for source file {}",
                key.display()
            )),
        }
    }

    /// Reparse the whole journal against the current ropes with `edited_key`'s
    /// rope replaced by `candidate`, then commit `candidate` to that file's rope
    /// (marking it dirty) and adopt the reparsed journal. `self` is left
    /// untouched on any validation failure.
    fn apply(
        &mut self,
        edited_key: &Path,
        candidate: Rope,
        expected: usize,
    ) -> Result<(), EditError> {
        let reparsed = self.validate_with(edited_key, &candidate, expected)?;
        self.commit(edited_key, candidate, reparsed)
    }

    /// Reparse the whole journal, overriding `edited_key`'s on-disk content with
    /// `candidate` and every other loaded file with its current (possibly
    /// already-edited) rope, then prove the edit did only what was asked.
    ///
    /// # What is checked (DL-4)
    /// The transaction COUNT used to be the whole guard, which is close to no
    /// guard at all: it is satisfied by an edit that deletes the right number of
    /// transactions from the wrong places. That is exactly how DL-1 wrote an
    /// unbalanced, hledger-rejecting journal and reported success. Three checks
    /// now have to pass:
    ///
    /// 1. **The count** is `expected`, as before.
    /// 2. **Every untouched transaction is byte-identical.** The before and
    ///    after transaction texts must agree on a common prefix and a common
    ///    suffix with at most one transaction between them on each side — see
    ///    [`check_single_change`]. A corrupted neighbor fails here even when it
    ///    still parses and still balances.
    /// 3. **No new unbalanced transaction anywhere.** The whole reparsed journal
    ///    goes through [`check_transaction_balances`] (PARSE-1's checker, so
    ///    hledger's exact rule including its two-commodity inferred conversion),
    ///    and any failure that was not already present before the edit rejects
    ///    it. Diffing against the before state matters: a journal that already
    ///    contains an unbalanced transaction must stay editable, or one bad row
    ///    freezes the whole file.
    fn validate_with(
        &self,
        edited_key: &Path,
        candidate: &Rope,
        expected: usize,
    ) -> Result<Journal, EditError> {
        let mut texts = self.rope_texts();
        // The edited file's text goes in, and its pre-edit text is kept aside
        // for the before state: one materialization of the journal serves both.
        let mut replaced = HashMap::new();
        let path = self.vault_path_of(edited_key)?;
        if let Some(old) = texts.insert(path.clone(), candidate.to_string()) {
            replaced.insert(path, old);
        }
        let before = transaction_sources(&self.journal, &self.text_before(&texts, &replaced))?;
        let reparsed = self.reparse(&texts)?;
        if reparsed.transactions.len() != expected {
            return Err(EditError::Internal(format!(
                "expected {expected} transactions after the edit, found {}",
                reparsed.transactions.len()
            )));
        }

        let after = transaction_sources(&reparsed, &self.text_of(&texts))?;
        check_single_change(&before, &after)?;
        check_no_new_imbalance(&self.journal, &before, &reparsed, &after)?;
        check_no_new_strict_finding(&self.journal, &reparsed)?;
        Ok(reparsed)
    }

    /// Every loaded file's current rope text, by vault path — the override map
    /// a reparse-to-validate starts from.
    fn rope_texts(&self) -> HashMap<VaultPath, String> {
        self.files
            .values()
            .map(|file| (file.path.clone(), file.rope.to_string()))
            .collect()
    }

    /// Look a source file's text up in `texts` by the key the parse records.
    fn text_of<'a>(
        &'a self,
        texts: &'a HashMap<VaultPath, String>,
    ) -> impl Fn(&Path) -> Option<&'a str> + 'a {
        move |key: &Path| {
            let path = self.files.get(key)?.path.clone();
            texts.get(&path).map(String::as_str)
        }
    }

    /// [`text_of`](Self::text_of) as it was before the edit: a file in
    /// `replaced` reads as its pre-edit text there, every other one as
    /// `texts` (which already holds the edited ones).
    fn text_before<'a>(
        &'a self,
        texts: &'a HashMap<VaultPath, String>,
        replaced: &'a HashMap<VaultPath, String>,
    ) -> impl Fn(&Path) -> Option<&'a str> + 'a {
        move |key: &Path| {
            let path = &self.files.get(key)?.path;
            replaced
                .get(path)
                .or_else(|| texts.get(path))
                .map(String::as_str)
        }
    }

    /// The vault path of the loaded file keyed by `key`.
    fn vault_path_of(&self, key: &Path) -> Result<VaultPath, EditError> {
        self.files
            .get(key)
            .map(|file| file.path.clone())
            .ok_or_else(|| self.no_buffer(key))
    }

    /// Reparse the whole journal through the vault with `texts` overriding
    /// what storage holds.
    fn reparse(&self, texts: &HashMap<VaultPath, String>) -> Result<Journal, EditError> {
        #[cfg(test)]
        REPARSES.with(|count| count.set(count.get() + 1));
        crate::parse::parse_reusing(
            &*self.vault,
            &self.main,
            self.main_key.clone(),
            &self.source_name,
            texts,
            self.conversions.clone(),
        )
        .map(|parsed| parsed.journal)
        .map_err(EditError::ParseInvalidAfterEdit)
    }

    /// Replace `edited_key`'s rope with `candidate` (marking it dirty) and adopt
    /// `reparsed` as the new journal.
    fn commit(
        &mut self,
        edited_key: &Path,
        candidate: Rope,
        reparsed: Journal,
    ) -> Result<(), EditError> {
        let file = self.files.get_mut(edited_key).ok_or_else(|| {
            EditError::Internal(format!(
                "no loaded buffer for source file {}",
                edited_key.display()
            ))
        })?;
        file.rope = candidate;
        file.dirty = true;
        self.journal = Arc::new(reparsed);
        Ok(())
    }

    /// [`commit`](Self::commit) for several files at once.
    fn commit_all(
        &mut self,
        candidates: BulkCandidates,
        reparsed: Journal,
    ) -> Result<(), EditError> {
        for (key, candidate) in candidates {
            let file = self.files.get_mut(&key).ok_or_else(|| {
                EditError::Internal(format!(
                    "no loaded buffer for source file {}",
                    key.display()
                ))
            })?;
            file.rope = candidate;
            file.dirty = true;
        }
        self.journal = Arc::new(reparsed);
        Ok(())
    }

    /// Append directive lines (`account`, `commodity`, `P` prices…) to the end
    /// of the main file, through the same whole-journal validation every edit
    /// gets: the result must re-parse, every transaction must stay byte for
    /// byte as it was, and no new imbalance may appear. `text` itself must
    /// parse on its own with no transactions, periodic or auto-posting rules,
    /// and may not `include` anything. For the assistant's proposals (declarations
    /// and prices); in memory like every edit, written by [`save`](Self::save).
    ///
    /// # Errors
    /// [`EditError::Unsupported`] for text that isn't only directives;
    /// [`EditError::ParseInvalidAfterEdit`] when the journal would not parse.
    /// On any error `self` is unchanged.
    pub fn append_directives(&mut self, text: &str) -> Result<(), EditError> {
        let key = self.main_key.clone();
        self.append_directives_at(key, text)
    }

    /// [`append_directives`](Self::append_directives) to the end of the
    /// journal's source file `file` instead of the main file, in that file's
    /// own line ending. For a linked bank account's declaration, written to
    /// the file its transactions go to.
    ///
    /// # Errors
    /// As [`append_directives`](Self::append_directives);
    /// [`EditError::Internal`] when `file` isn't one of the journal's files;
    /// [`EditError::ExternalChange`] when it changed since the parse.
    pub fn append_directives_to(&mut self, text: &str, file: &VaultPath) -> Result<(), EditError> {
        let key = self.buffer(file)?;
        self.append_directives_at(key, text)
    }

    fn append_directives_at(&mut self, key: PathBuf, text: &str) -> Result<(), EditError> {
        let text = text.trim_matches('\n');
        if text.trim().is_empty() {
            return Ok(());
        }
        let includes = text.lines().any(|line| {
            let line = line.trim_start().to_ascii_lowercase();
            line.starts_with("include") || line.starts_with("!include")
        });
        let alone = crate::parse::parse_journal(text, "directives").map_err(|error| {
            EditError::Unsupported(format!("those directives don't parse: {error}"))
        })?;
        if includes
            || !alone.transactions.is_empty()
            || !alone.periodic_transactions.is_empty()
            || !alone.auto_rules.is_empty()
        {
            return Err(EditError::Unsupported(
                "only account, commodity and price directives can be added this way".to_string(),
            ));
        }
        let mut candidate = self.rope_for(&key)?.clone();
        let current = candidate.to_string();
        let separator = match (
            current.is_empty(),
            current.ends_with("\n\n") || current.ends_with("\n\r\n"),
            current.ends_with('\n'),
        ) {
            (true, _, _) | (_, true, _) => "",
            (_, _, true) => "\n",
            _ => "\n\n",
        };
        // In the file's own line ending, as `append_to` writes: a CRLF
        // journal gets CRLF lines.
        let eol = dominant_terminator(&candidate);
        let added =
            with_line_terminator(&format!("{separator}{}\n", text.replace("\r\n", "\n")), eol);
        candidate.insert(candidate.len_chars(), &added);
        let expected = self.journal.transactions.len();
        self.apply(&key, candidate, expected)
    }

    /// Add `account` declarations to the journal's source file `file`, rendered
    /// and placed by the accounts editor ([`crate::accounts::AccountDoc`]):
    /// right after the file's last `account` line, or at its end when it has
    /// none, exactly where Settings → Accounts puts a new one. Then the
    /// whole-journal validation every edit gets. In memory like every edit,
    /// written by [`save`](Self::save).
    ///
    /// # Errors
    /// [`EditError::Unsupported`] for a plan the accounts editor refuses (a
    /// name or tag it won't write) or one that isn't only
    /// [`AccountEdit::Declare`](crate::accounts::AccountEdit::Declare)s;
    /// [`EditError::Internal`] when `file` isn't one of the journal's files;
    /// [`EditError::ExternalChange`] when it changed since the parse;
    /// [`EditError::ParseInvalidAfterEdit`] when the journal would not parse.
    /// On any error `self` is unchanged.
    pub fn declare_accounts(
        &mut self,
        file: &VaultPath,
        plan: &crate::accounts::AccountPlan,
    ) -> Result<(), EditError> {
        if plan.edits.is_empty() {
            return Ok(());
        }
        if !plan
            .edits
            .iter()
            .all(|edit| matches!(edit, crate::accounts::AccountEdit::Declare { .. }))
        {
            return Err(EditError::Unsupported(
                "only new account declarations can be added this way".to_string(),
            ));
        }
        let key = self.buffer(file)?;
        let text = self.rope_for(&key)?.to_string();
        let doc = crate::accounts::AccountDoc::parse(&text);
        let refused =
            |error: crate::accounts::AccountError| EditError::Unsupported(error.to_string());
        let declared = doc.apply(plan).map_err(refused)?;
        doc.verify(plan, &declared).map_err(refused)?;
        let expected = self.journal.transactions.len();
        self.apply(&key, Rope::from_str(&declared), expected)
    }

    /// Whether every account in the journal keeps its name, and every entry
    /// what it says, with `aliases` taken out of their files. Changes nothing.
    ///
    /// # Errors
    /// As [`remove_aliases`](Self::remove_aliases), but for a journal that
    /// would not parse, which is `false`.
    pub fn reads_same_without(
        &mut self,
        aliases: &[&crate::model::AliasDirective],
    ) -> Result<bool, EditError> {
        match self.without_aliases(aliases) {
            Ok((_, reparsed)) => Ok(same_reading(&self.journal, &reparsed)),
            Err(EditError::ParseInvalidAfterEdit(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Take the lines of `aliases` out of their files, when that leaves the
    /// journal reading the same. In memory like every edit, written by
    /// [`save`](Self::save).
    ///
    /// # Errors
    /// [`EditError::Unsupported`] when an account would get another name, or a
    /// line is not the alias it was; [`EditError::Internal`] for a file that
    /// isn't one of the journal's; [`EditError::ExternalChange`] when a file
    /// changed since the parse; [`EditError::ParseInvalidAfterEdit`] when the
    /// journal would not parse. On any error `self` is unchanged.
    pub fn remove_aliases(
        &mut self,
        aliases: &[&crate::model::AliasDirective],
    ) -> Result<(), EditError> {
        let (texts, reparsed) = self.without_aliases(aliases)?;
        if !same_reading(&self.journal, &reparsed) {
            return Err(EditError::Unsupported(
                "the journal would read differently without those aliases".to_string(),
            ));
        }
        for (key, text) in texts {
            if let Some(file) = self.files.get_mut(&key) {
                file.rope = Rope::from_str(&text);
                file.dirty = true;
            }
        }
        self.journal = Arc::new(reparsed);
        Ok(())
    }

    /// Each file's text without the lines of `aliases`, and the journal it all
    /// reads as then.
    fn without_aliases(
        &mut self,
        aliases: &[&crate::model::AliasDirective],
    ) -> Result<(Vec<(PathBuf, String)>, Journal), EditError> {
        let mut lines: HashMap<&Path, Vec<u32>> = HashMap::new();
        for alias in aliases {
            lines
                .entry(&alias.source_file)
                .or_default()
                .push(alias.position.line);
        }
        let mut edited = Vec::new();
        for (file, lines) in lines {
            let path = self.source_path(file).ok_or_else(|| self.no_buffer(file))?;
            let key = self.buffer(&path)?;
            let doc = crate::aliases::AliasDoc::parse(&self.rope_for(&key)?.to_string());
            let refused =
                |error: crate::aliases::AliasError| EditError::Unsupported(error.to_string());
            let edits = lines
                .iter()
                .map(|line| {
                    let at = doc.lines().iter().find(|alias| alias.line == *line);
                    at.map(|alias| crate::aliases::AliasEdit::Delete { index: alias.index })
                })
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| {
                    EditError::Unsupported("that line is no longer an alias".to_string())
                })?;
            let plan = crate::aliases::AliasPlan { edits };
            let text = doc.apply(&plan).map_err(refused)?;
            doc.verify(&plan, &text).map_err(refused)?;
            edited.push((key, text));
        }
        let mut texts = self.rope_texts();
        for (key, text) in &edited {
            texts.insert(self.vault_path_of(key)?, text.clone());
        }
        let reparsed = self.reparse(&texts)?;
        Ok((edited, reparsed))
    }

    /// Track `commodity`'s lots by `method` (`FIFO`, …), or stop tracking them
    /// (`None`): the `lots:` tag on its `commodity` directive, which is how
    /// hledger 2 turns lot tracking on ([`crate::lots::track`]).
    /// A tag already written is changed in place; else the first directive
    /// for the commodity gets one; else a directive is appended to the main
    /// file. In memory like every edit; every transaction stays byte for
    /// byte as it was. Returns whether anything changed.
    ///
    /// # Errors
    /// [`EditError::Unsupported`] for a method hledger does not know, or a
    /// tag the journal still reads otherwise afterwards (one written
    /// somewhere this does not edit, such as a `D` directive's commodity);
    /// as [`append_directives`](Self::append_directives) and
    /// [`edit_lines`](Self::edit_lines) otherwise.
    pub fn set_commodity_lots(
        &mut self,
        commodity: &Commodity,
        method: Option<&str>,
    ) -> Result<bool, EditError> {
        use crate::lots::track::{Plan, method_name, new_directive, plan};
        let method = match method {
            Some(method) => Some(method_name(method).ok_or_else(|| {
                EditError::Unsupported(format!(
                    "`{method}` is not a lot method hledger knows; use one of {}",
                    crate::lots::METHODS.join(", ")
                ))
            })?),
            None => None,
        };
        let paths: Vec<VaultPath> = self.sources.iter().map(|(path, _)| path.clone()).collect();
        let mut first_untagged: Option<(VaultPath, crate::lots::track::TagEdit)> = None;
        let mut chosen: Option<(VaultPath, crate::lots::track::TagEdit)> = None;
        let mut unchanged = false;
        for path in paths {
            let text = self.source_text(&path)?;
            match plan(&text, commodity, method) {
                Plan::Edit { edit, tagged: true } => {
                    chosen = Some((path, edit));
                    break;
                }
                Plan::Edit {
                    edit,
                    tagged: false,
                } => {
                    if first_untagged.is_none() {
                        first_untagged = Some((path, edit));
                    }
                }
                Plan::Unchanged => {
                    unchanged = true;
                    break;
                }
                Plan::NoDirective | Plan::Untagged => {}
            }
        }
        if unchanged {
            return Ok(false);
        }
        match (chosen.or(first_untagged), method) {
            // The directive lives in a shared file outside the books: tracking
            // lots is not an edit of what that file holds (#157).
            (Some((path, _)), _) if self.is_outside_folder(&path) => {
                return Err(EditError::OutsideFolder {
                    file: path.to_string(),
                });
            }
            (Some((path, edit)), _) => {
                let key = self.buffer(&path)?;
                let rope = self.rope_for(&key)?;
                let lines = Lines::new(rope);
                let line0 = edit.line - 1;
                let start = lines.line_to_char(line0)?;
                let end = lines.line_to_char(line0 + 1)?;
                let current = lines.text(line0).unwrap_or_default();
                let terminator = if current.ends_with("\r\n") {
                    "\r\n"
                } else if current.ends_with('\n') {
                    "\n"
                } else {
                    ""
                };
                if current[..current.len() - terminator.len()] != edit.expected {
                    return Err(EditError::ExternalChange);
                }
                let mut candidate = rope.clone();
                candidate.remove(start..end);
                if let Some(new) = &edit.replacement {
                    candidate.insert(start, &format!("{new}{terminator}"));
                }
                self.apply_untouched(&key, candidate)?;
            }
            (None, Some(method)) => self.append_directives(&new_directive(commodity, method))?,
            (None, None) => return Ok(false),
        }
        let now = crate::lots::tracked_commodities(&self.journal)
            .into_iter()
            .find(|(tracked, _)| tracked == commodity)
            .map(|(_, method)| method);
        if now != method {
            return Err(EditError::Unsupported(format!(
                "{} still reads as tracked by {}; change its lots: tag in the journal file",
                commodity.0,
                now.unwrap_or("nothing")
            )));
        }
        Ok(true)
    }

    /// Put each of `paths` back in date order with [`crate::sort`], in memory
    /// like every edit ([`save`](Self::save) writes it). For a caller that
    /// keeps the journal sorted as it changes it (the `autoSortJournal`
    /// preference): the assistant sorts the files its proposal touched.
    ///
    /// A file that is already in order, that the editor holds no buffer for,
    /// or whose dates the sort will not read (a yearless one,
    /// [`SortError::UnreadableDate`](crate::sort::SortError::UnreadableDate))
    /// is left as it is: keeping order is best effort, never a reason to
    /// refuse the edit it follows.
    ///
    /// Verified like every edit, adapted to a reorder: the journal must
    /// re-parse with exactly the same transactions — the same source text, in
    /// the same file, only their order changed — and no new imbalance.
    ///
    /// Returns how many transactions moved.
    ///
    /// # Errors
    /// [`EditError::Internal`] when the sort refuses for any other reason or
    /// the result does not hold the same transactions;
    /// [`EditError::ParseInvalidAfterEdit`] when it would not parse. On any
    /// error `self` is unchanged.
    pub fn sort_sources(&mut self, paths: &[VaultPath]) -> Result<usize, EditError> {
        self.sort_sources_following(paths, &[])
            .map(|(moved, _)| moved)
    }

    /// [`sort_sources`](Self::sort_sources), also saying where each of
    /// `follow` ended up. A sort renumbers every transaction after the first
    /// one it moves, so a caller that reports an edited transaction back by
    /// its [`Tindex`] (the edit popup, a review batch) asks here for its new
    /// one. Same order as `follow`; a [`Tindex`] the journal doesn't hold is
    /// returned as it was.
    ///
    /// Followed by its file and exact text, and the sort is stable, so of
    /// several byte-identical transactions in one file, the n-th before is
    /// the n-th after.
    ///
    /// # Errors
    /// As [`sort_sources`](Self::sort_sources).
    pub fn sort_sources_following(
        &mut self,
        paths: &[VaultPath],
        follow: &[Tindex],
    ) -> Result<(usize, Vec<Tindex>), EditError> {
        // A file outside the main journal's folder is never reordered: a sort
        // is never the user's own edit of what it holds (#157).
        let planned: Vec<(PathBuf, String, usize)> = paths
            .iter()
            .filter(|path| !self.is_outside_folder(path))
            .filter_map(|path| self.files.iter().find(|(_, file)| file.path == *path))
            .map(|(key, file)| {
                let text = file.rope.to_string();
                let refused =
                    |error: crate::sort::SortError| EditError::Internal(error.to_string());
                match crate::sort::plan(&text) {
                    Ok(plan) if !plan.unchanged => crate::sort::apply(&text, &plan)
                        .map(|sorted| Some((key.clone(), sorted, plan.moves.len())))
                        .map_err(refused),
                    Ok(_) | Err(crate::sort::SortError::UnreadableDate { .. }) => Ok(None),
                    Err(error) => Err(refused(error)),
                }
            })
            .filter_map(Result::transpose)
            .collect::<Result<_, _>>()?;
        if planned.is_empty() {
            return Ok((0, follow.to_vec()));
        }

        let mut texts = self.rope_texts();
        let mut replaced = HashMap::new();
        for (key, sorted, _) in &planned {
            let path = self.vault_path_of(key)?;
            if let Some(old) = texts.insert(path.clone(), sorted.clone()) {
                replaced.insert(path, old);
            }
        }
        let before = transaction_sources(&self.journal, &self.text_before(&texts, &replaced))?;
        let reparsed = self.reparse(&texts)?;
        let after = transaction_sources(&reparsed, &self.text_of(&texts))?;
        if same_set(&before) != same_set(&after) {
            return Err(EditError::Internal(
                "the date sort did not keep exactly the same transactions; nothing was changed"
                    .to_string(),
            ));
        }
        check_no_new_imbalance(&self.journal, &before, &reparsed, &after)?;
        check_no_new_strict_finding(&self.journal, &reparsed)?;
        let followed: Vec<Tindex> = follow
            .iter()
            .map(|&index| {
                self.journal
                    .transactions
                    .iter()
                    .position(|t| t.index == index)
                    .and_then(|at| {
                        let key = same_text(&before[at]);
                        let nth = before[..at].iter().filter(|s| same_text(s) == key).count();
                        after
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| same_text(s) == key)
                            .nth(nth)
                            .and_then(|(at, _)| reparsed.transactions.get(at))
                            .map(|t| t.index)
                    })
                    .unwrap_or(index)
            })
            .collect();

        let moved = planned.iter().map(|(_, _, moves)| moves).sum();
        for (key, sorted, _) in planned {
            let file = self.files.get_mut(&key).ok_or_else(|| {
                EditError::Internal(format!(
                    "no loaded buffer for source file {}",
                    key.display()
                ))
            })?;
            file.rope = Rope::from_str(&sorted);
            file.dirty = true;
        }
        self.journal = Arc::new(reparsed);
        Ok((moved, followed))
    }

    /// The place in [`Self::vault`] of the source file the parse recorded as
    /// `key` ([`Transaction::source_file`], an account declaration's
    /// `source_file`), when it is one of this journal's files.
    #[must_use]
    pub fn source_path(&self, key: &Path) -> Option<VaultPath> {
        if key == self.main_key {
            return Some(self.main.clone());
        }
        let path = self.vault.vault_path(key).ok()?;
        self.sources
            .iter()
            .any(|(source, _)| *source == path)
            .then_some(path)
    }

    /// The current text of the journal's source file `path`, edits included.
    /// A file that holds only directives isn't buffered when the journal is
    /// opened; this reads it now and keeps a buffer for it, refusing
    /// ([`EditError::ExternalChange`]) when its bytes are no longer the ones
    /// the parse read.
    ///
    /// # Errors
    /// [`EditError::Internal`] when `path` isn't one of the journal's files;
    /// [`EditError::ExternalChange`] or [`EditError::Io`] reading it.
    pub fn source_text(&mut self, path: &VaultPath) -> Result<String, EditError> {
        let key = self.buffer(path)?;
        Ok(self.rope_for(&key)?.to_string())
    }

    /// The buffer key for source file `path`, reading it into a new buffer
    /// when it has none yet (checked against the revision the parse read).
    fn buffer(&mut self, path: &VaultPath) -> Result<PathBuf, EditError> {
        if let Some((key, _)) = self.files.iter().find(|(_, file)| file.path == *path) {
            return Ok(key.clone());
        }
        let known = self
            .sources
            .iter()
            .find(|(source, _)| source == path)
            .ok_or_else(|| {
                if self.data.iter().any(|data| data.path == *path) {
                    EditError::FromCsv {
                        file: path.to_string(),
                    }
                } else {
                    EditError::Internal(format!("{path} is not one of the journal's files"))
                }
            })?
            .1
            .clone()
            .ok_or(EditError::ExternalChange)?;
        let (bytes, revision) = self.vault.read_pinned(path, None).map_err(storage_error)?;
        if !known.fingerprint.content_matches(&revision.fingerprint) {
            return Err(EditError::ExternalChange);
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| EditError::Internal(format!("{path} is not UTF-8 text")))?;
        let key = if *path == self.main {
            self.main_key.clone()
        } else {
            self.vault.key(path)
        };
        self.files
            .insert(key.clone(), FileBuf::new(path.clone(), &text, revision));
        Ok(key)
    }

    /// Rewrite or delete whole lines of one source file, outside every
    /// transaction, periodic transaction and auto-posting rule, for the assistant's
    /// account clean-up (a renamed or retired `account` directive, a comment
    /// that no longer says what's true).
    ///
    /// Narrow on purpose: each line must be exactly `expected` now, and both
    /// it and its replacement must be a comment, a blank line or an `account`
    /// directive (top level only; an indented comment stays an indented
    /// comment or goes). Nothing else in a file — `include`, `alias`,
    /// `decimal-mark`, prices, `apply account` — changes what other lines mean
    /// as quietly, so none of it is editable here. Line numbers are the file's
    /// as it is before this call; the edits land together.
    ///
    /// Then the whole-journal validation every edit gets, stricter: the same
    /// transactions byte for byte (none may change at all), and the same
    /// periodic transactions and rules.
    ///
    /// # Errors
    /// [`EditError::LineRefused`] naming the first line refused;
    /// [`EditError::ParseInvalidAfterEdit`] when the journal would not parse;
    /// [`EditError::Internal`] when a transaction or rule would change, or
    /// `path` isn't one of the journal's files. On any error the books are
    /// unchanged (the file may now be buffered, unedited).
    pub fn edit_lines(&mut self, path: &VaultPath, edits: &[LineEdit]) -> Result<(), EditError> {
        if edits.is_empty() {
            return Ok(());
        }
        let key = self.buffer(path)?;
        let rope = self.rope_for(&key)?;
        let lines = Lines::new(rope);
        let held: Vec<(usize, usize)> = self
            .journal
            .transactions
            .iter()
            .filter(|t| t.source_file == key)
            .map(|t| t.source_span)
            .chain(
                self.journal
                    .periodic_transactions
                    .iter()
                    .filter(|t| t.source_file == key)
                    .map(|t| t.source_span),
            )
            .chain(
                self.journal
                    .auto_rules
                    .iter()
                    .filter(|r| r.source_file == key)
                    .map(|r| r.source_span),
            )
            .map(|(start, end)| (start.line as usize, end.line as usize))
            .collect();
        let mut sorted: Vec<&LineEdit> = edits.iter().collect();
        sorted.sort_by_key(|edit| std::cmp::Reverse(edit.line));
        if sorted.windows(2).any(|pair| pair[0].line == pair[1].line) {
            let line = sorted
                .windows(2)
                .find(|pair| pair[0].line == pair[1].line)
                .map_or(0, |pair| pair[0].line);
            return Err(refused(line, "is named twice"));
        }
        let mut candidate = rope.clone();
        for edit in sorted {
            let line0 = edit
                .line
                .checked_sub(1)
                .ok_or_else(|| refused(0, "lines count from 1"))?;
            let current = lines
                .text(line0)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| refused(edit.line, "is past the end of the file"))?;
            let terminator = if current.ends_with("\r\n") {
                "\r\n"
            } else if current.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            let current = &current[..current.len() - terminator.len()];
            if current != edit.expected {
                return Err(refused(
                    edit.line,
                    &format!("is \"{current}\", not \"{}\"", edit.expected),
                ));
            }
            if held
                .iter()
                .any(|&(start, end)| start <= edit.line && edit.line < end.max(start + 1))
            {
                return Err(refused(
                    edit.line,
                    "is part of a transaction or rule; change those with transaction edits",
                ));
            }
            let old = LooseLine::of(current).ok_or_else(|| {
                refused(
                    edit.line,
                    "is not a comment, blank line or account declaration, which are the only lines that can be edited this way",
                )
            })?;
            let start = lines.line_to_char(line0)?;
            let end = lines.line_to_char(line0 + 1)?;
            match &edit.replacement {
                None => {
                    candidate.remove(start..end);
                }
                Some(new) => {
                    if new.chars().any(|c| c.is_control() && c != '\t') || new.len() > 500 {
                        return Err(refused(
                            edit.line,
                            "the new text must be one line of at most 500 characters",
                        ));
                    }
                    if !old.may_become(LooseLine::of(new)) {
                        return Err(refused(
                            edit.line,
                            if old == LooseLine::IndentedComment {
                                "an indented comment can only become another indented comment"
                            } else {
                                "the new text must be a comment, a blank line or an account declaration"
                            },
                        ));
                    }
                    candidate.remove(start..end);
                    candidate.insert(start, &format!("{new}{terminator}"));
                }
            }
        }
        self.apply_untouched(&key, candidate)
    }

    /// Commit `candidate` as `key`'s text only if every transaction comes
    /// back byte for byte, and every periodic transaction and rule says what
    /// it said: [`edit_lines`](Self::edit_lines)' validation.
    fn apply_untouched(&mut self, key: &Path, candidate: Rope) -> Result<(), EditError> {
        let mut texts = self.rope_texts();
        let mut replaced = HashMap::new();
        let path = self.vault_path_of(key)?;
        if let Some(old) = texts.insert(path.clone(), candidate.to_string()) {
            replaced.insert(path, old);
        }
        let before = transaction_sources(&self.journal, &self.text_before(&texts, &replaced))?;
        let reparsed = self.reparse(&texts)?;
        let after = transaction_sources(&reparsed, &self.text_of(&texts))?;
        let same_transactions = before.len() == after.len()
            && before
                .iter()
                .zip(&after)
                .all(|(a, b)| a.0 == b.0 && strip_terminator(a.1) == strip_terminator(b.1));
        let periodic = |journal: &Journal| -> Vec<(String, String, usize)> {
            journal
                .periodic_transactions
                .iter()
                .map(|t| (t.description.clone(), t.comment.clone(), t.postings.len()))
                .collect()
        };
        let rules = |journal: &Journal| -> Vec<(String, String, usize)> {
            journal
                .auto_rules
                .iter()
                .map(|r| (r.raw.clone(), r.comment.clone(), r.postings.len()))
                .collect()
        };
        if !same_transactions
            || periodic(&self.journal) != periodic(&reparsed)
            || rules(&self.journal) != rules(&reparsed)
        {
            return Err(EditError::Internal(
                "that line edit would change a transaction or rule".to_string(),
            ));
        }
        self.commit(key, candidate, reparsed)
    }

    /// Delete the transaction with `index`.
    ///
    /// The comment block written directly above it goes too: hledger 2 reads
    /// it as part of the transaction, and left behind it would
    /// describe whichever transaction came next. See [`carried_comment_start`]
    /// for the lines that stay: an org heading, and a file's own preamble.
    ///
    /// Removes the transaction's `source_span` from ITS OWN file's rope, plus any
    /// trailing indented comment lines that belong to it, plus **one** following
    /// blank line. That blank-line rule keeps a transaction sitting between two
    /// others from leaving a double blank, without eating a neighbor's separating
    /// blank. When the deletion instead runs to end-of-file (the transaction was
    /// the last content), one *preceding* blank line is dropped so the file does
    /// not end on a dangling separator. Either way only blank lines — owned by no
    /// transaction — are touched beyond the span, so every *other* transaction's
    /// source text (in this and every other file) is left byte-identical.
    ///
    /// # Errors
    /// [`EditError::TransactionNotFound`] if no such transaction exists, or
    /// [`EditError::ParseInvalidAfterEdit`] if (unexpectedly) the result does not
    /// re-parse. On any error `self` is unchanged.
    pub fn delete_transaction(&mut self, index: Tindex) -> Result<(), EditError> {
        self.delete_transactions(&[index])
    }

    /// Delete an entry [`add_checkpoints`](Self::add_checkpoints) wrote, with
    /// the blank line it put above it when none was there: when what follows
    /// it is written right below.
    ///
    /// # Errors
    /// As [`delete_transaction`](Self::delete_transaction).
    pub(crate) fn delete_checkpoint(&mut self, index: Tindex) -> Result<(), EditError> {
        self.delete(&[index], true)
    }

    /// [`delete_transaction`](Self::delete_transaction) for each of `indices`,
    /// as one edit with one reparse: they all go, or `self` is unchanged.
    ///
    /// # Errors
    /// As [`delete_transaction`](Self::delete_transaction).
    pub fn delete_transactions(&mut self, indices: &[Tindex]) -> Result<(), EditError> {
        self.delete(indices, false)
    }

    fn delete(&mut self, indices: &[Tindex], were_inserted: bool) -> Result<(), EditError> {
        let removed = self.positions_of(indices)?;
        if removed.is_empty() {
            return Ok(());
        }
        let candidates = self.without_all(&removed, were_inserted)?;
        let reparsed = self.validate_without(&candidates, &removed)?;
        self.commit_all(candidates, reparsed)
    }

    fn positions_of(&self, indices: &[Tindex]) -> Result<BTreeSet<usize>, EditError> {
        indices
            .iter()
            .map(|index| {
                self.position_of(*index)
                    .ok_or(EditError::TransactionNotFound(index.0))
            })
            .collect()
    }

    /// The text of each file that has a transaction of `removed`, without those.
    fn without_all(
        &self,
        removed: &BTreeSet<usize>,
        were_inserted: bool,
    ) -> Result<BulkCandidates, EditError> {
        let mut by_file: HashMap<&Path, Vec<&Transaction>> = HashMap::new();
        for &position in removed {
            let txn = &self.journal.transactions[position];
            by_file.entry(&txn.source_file).or_default().push(txn);
        }
        by_file
            .into_iter()
            .map(|(key, members)| {
                let text = self.without(key, members, were_inserted)?;
                Ok((key.to_path_buf(), text))
            })
            .collect()
    }

    /// The text of the file keyed by `key` without `members`, which are in it.
    /// Where they `were_inserted`, the blank line above goes if none is below.
    fn without(
        &self,
        key: &Path,
        members: Vec<&Transaction>,
        were_inserted: bool,
    ) -> Result<Rope, EditError> {
        let rope = self.rope_for(key)?;
        let lines = Lines::new(rope);
        let mut ranges: Vec<(usize, usize)> = members
            .into_iter()
            .map(|txn| deleted_lines(&lines, txn))
            .collect();
        ranges.sort_unstable();
        // Neighbours go as one, for what is left around them.
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
        for (first, last) in ranges {
            match merged.last_mut() {
                Some(before) if first <= before.1 => before.1 = before.1.max(last),
                _ => merged.push((first, last)),
            }
        }
        let mut candidate = rope.clone();
        for (first, last) in merged.into_iter().rev() {
            let end = lines.line_to_char(last)?;
            // If the deletion runs to end-of-file, drop one preceding blank so
            // the file does not end on a dangling separator.
            let is_tight = were_inserted && !lines.is_blank(last - 1);
            let alone_below = end == rope.len_chars() || is_tight;
            let dangling = alone_below && first > 0 && lines.is_blank(first - 1);
            let start = lines.line_to_char(first - usize::from(dangling))?;
            candidate.remove(start..end);
        }
        Ok(candidate)
    }

    /// The journal with `candidates` in place of what it has of those files, once
    /// it is shown to be this one without the transactions at `removed`.
    fn validate_without(
        &self,
        candidates: &BulkCandidates,
        removed: &BTreeSet<usize>,
    ) -> Result<Journal, EditError> {
        let mut texts = self.rope_texts();
        let mut replaced = HashMap::new();
        for (key, candidate) in candidates {
            let path = self.vault_path_of(key)?;
            if let Some(old) = texts.insert(path.clone(), candidate.to_string()) {
                replaced.insert(path, old);
            }
        }
        let before = transaction_sources(&self.journal, &self.text_before(&texts, &replaced))?;
        let reparsed = self.reparse(&texts)?;
        let after = transaction_sources(&reparsed, &self.text_of(&texts))?;
        let kept: Vec<&TxnSource<'_>> = before
            .iter()
            .enumerate()
            .filter(|(position, _)| !removed.contains(position))
            .map(|(_, source)| source)
            .collect();
        let only_those = kept.len() == after.len()
            && kept.iter().zip(&after).all(|(was, now)| {
                was.0 == now.0 && strip_terminator(was.1) == strip_terminator(now.1)
            });
        if !only_those {
            return Err(EditError::Internal(
                "taking a transaction out changed another one; only the addressed transactions \
                 may change"
                    .to_string(),
            ));
        }
        check_no_new_imbalance(&self.journal, &before, &reparsed, &after)?;
        check_no_new_strict_finding(&self.journal, &reparsed)?;
        Ok(reparsed)
    }

    /// Add `txn` to the journal at `position`.
    ///
    /// The transaction is formatted with [`format_transaction`] and inserted with
    /// exactly one blank line of separation. When an amount carries a lot, the
    /// amountless leg beside it is written out first
    /// ([`crate::lot_writer::with_explicit_balancing_leg`]). It must balance (a single posting
    /// may elide its amount — an empty `amounts` vec — to be inferred on
    /// re-parse). After insertion the whole journal is re-parsed and the new
    /// transaction is checked to balance and to round-trip to the intended
    /// value.
    ///
    /// # Placement
    /// [`InsertPosition::Append`] appends to the **main** file. With
    /// [`InsertPosition::DateOrdered`] the new transaction is written into the file
    /// that holds its chronological neighbors — after the latest transaction dated
    /// `<=` the new one (in that file), or before the earliest when the new one
    /// precedes them all — so a per-year/per-month `include`d file receives the row.
    /// An empty journal falls back to appending to the main file. Only that one
    /// file's rope is edited (and, on [`save`](Self::save), written).
    ///
    /// # Errors
    /// [`EditError::Unbalanced`], [`EditError::Unsupported`] (a posting with
    /// multiple commodity amounts), [`EditError::ParseInvalidAfterEdit`],
    /// [`EditError::RoundTripMismatch`], or [`EditError::Internal`]. On any error
    /// `self` is unchanged.
    pub fn add_transaction(
        &mut self,
        txn: &Transaction,
        position: InsertPosition,
    ) -> Result<(), EditError> {
        self.add_placed(txn, &|editor: &Self, body: &str, txn: &Transaction| {
            editor.placement_for(body, txn, position)
        })
    }

    /// [`add_transaction`](Self::add_transaction) into the source file
    /// `file`, which the caller chose (a tracker entry goes to the
    /// file its `file:` tag names, or the one holding its latest posting).
    /// Date-ordered within that file: after its latest transaction dated `<=`
    /// the new one, before its earliest when the new one precedes them all,
    /// appended when it holds none (a directive-only file is read now, checked
    /// against the revision the parse read).
    ///
    /// The caller's choice is kept even when `file` is outside the main
    /// journal's folder: that is for the caller to allow (a user's own entry
    /// may write through a link) or refuse
    /// ([`is_outside_folder`](Self::is_outside_folder)).
    ///
    /// # Errors
    /// As [`add_transaction`](Self::add_transaction); [`EditError::Internal`]
    /// when `file` isn't one of the journal's files;
    /// [`EditError::ExternalChange`] when it changed since the parse.
    pub fn add_transaction_to(
        &mut self,
        txn: &Transaction,
        file: &VaultPath,
    ) -> Result<(), EditError> {
        let key = self.buffer(file)?;
        self.add_placed(txn, &|editor: &Self, body: &str, txn: &Transaction| {
            editor.placement_in_file(&key, body, txn)
        })
    }

    /// The body of [`add_transaction`](Self::add_transaction) and
    /// [`add_transaction_to`](Self::add_transaction_to), `place` saying where
    /// the formatted transaction goes.
    fn add_placed(
        &mut self,
        txn: &Transaction,
        place: &dyn Fn(&Self, &str, &Transaction) -> Result<Placement, EditError>,
    ) -> Result<(), EditError> {
        if let Cow::Owned(filled) = balancing_leg_written(txn)? {
            return self.add_placed(&filled, place);
        }
        if txn.postings.iter().any(|p| p.amounts.len() > 1) {
            return Err(EditError::Unsupported(
                "a posting carries multiple commodity amounts".to_string(),
            ));
        }
        require_balanced_in(&self.journal, txn)?;

        let body = format_transaction(txn);
        let Placement {
            file_key,
            insertion,
        } = place(self, &body, txn)?;
        let prefix_len = insertion.prefix.chars().count();
        let header_char = insertion.offset + prefix_len;

        let expected = self.journal.transactions.len() + 1;
        let mut candidate = self.rope_for(&file_key)?.clone();
        candidate.insert(insertion.offset, &insertion.prefix);
        candidate.insert(insertion.offset + prefix_len, &insertion.body);
        let reparsed = self.validate_with(&file_key, &candidate, expected)?;

        let added = locate_in_file(&candidate, &reparsed, &file_key, header_char)?;
        require_balanced_in(&reparsed, added)?;
        if let Some(difference) = transaction_difference(txn, added) {
            return Err(EditError::RoundTripMismatch(Some(difference)));
        }

        self.commit(&file_key, candidate, reparsed)
    }

    /// Add several transactions to the journal in ONE edit.
    ///
    /// [`add_transaction`](Self::add_transaction) (singular), called once per
    /// transaction, re-parses and re-verifies the WHOLE journal on every call
    /// — the journal growing by one transaction each time. For a batch of `N`
    /// that is `O(N)` full reparses of an ever-growing journal, i.e.
    /// `O(N × (existing size + N))` overall: genuinely too slow to finish for
    /// a several-thousand-row import (a real QuickBooks Online export timed
    /// out client-side well before it could complete). This method performs
    /// the SAME validation, to the SAME standard, but exactly ONE reparse for
    /// the whole batch, by:
    ///
    /// 1. Structurally validating every input transaction (the same
    ///    multiple-commodity-amount and balance checks
    ///    [`add_transaction`](Self::add_transaction) does) BEFORE touching any
    ///    rope, so a bad transaction anywhere in the batch is caught before
    ///    any edit is attempted.
    /// 2. Computing where every transaction lands — via the SAME private
    ///    [`placement_for`](Self::placement_for) [`add_transaction`](Self::add_transaction)
    ///    uses — against the CURRENT, unmodified journal. Every placement is
    ///    computed against the identical starting state, so N independent
    ///    calls are as cheap as one.
    /// 3. Grouping transactions that land at the identical (file, offset) —
    ///    i.e. anchored on the same neighbor(s) — into ONE combined,
    ///    date-ordered insertion per gap, built to read identically
    ///    (blank-line for blank-line) to what N sequential single inserts at
    ///    that position would have produced. See [`build_bulk_groups`](Self::build_bulk_groups).
    /// 4. Splicing each file's combined insertions in DESCENDING offset order,
    ///    so every offset (computed once, in step 2, against the original
    ///    rope) stays valid as later, lower-offset insertions are applied.
    ///    See [`apply_bulk_groups`](Self::apply_bulk_groups).
    /// 5. Reparsing the whole journal EXACTLY ONCE and verifying: the new
    ///    count is `original + N`; every one of the N new transactions
    ///    (located by file + header line, like [`locate_in_file`]) balances
    ///    and round-trips to the transaction that was meant to land there;
    ///    and every OTHER transaction — everything not part of this batch —
    ///    is still byte-identical to its pre-edit source (generalizing
    ///    [`check_single_change`]'s "at most one may differ" to "exactly
    ///    these N, and no others, may differ"). See
    ///    [`validate_bulk_with`](Self::validate_bulk_with).
    /// 6. Only once every check has passed: adopting every touched file's
    ///    candidate rope (marking each dirty) and the reparsed journal. On ANY
    ///    failure `self` is left completely unchanged, exactly like
    ///    [`add_transaction`](Self::add_transaction).
    ///
    /// [`add_transaction`](Self::add_transaction) itself, and
    /// [`check_single_change`]'s "at most one transaction may differ"
    /// invariant, are UNCHANGED and unused by this path — every other edit in
    /// the app (the manual add-transaction UI, status changes, description
    /// edits, deletes) keeps exactly the strictness it always had.
    ///
    /// An empty `transactions` is a no-op success.
    ///
    /// # Errors
    /// [`EditError::BulkTransaction`] when the failure is attributable to ONE
    /// specific input transaction (it fails the same structural check, or the
    /// same balance/round-trip guard, [`add_transaction`](Self::add_transaction)
    /// would have raised for it alone) — `index` is that transaction's 0-based
    /// position in `transactions`. A failure that cannot be pinned on one
    /// transaction (the combined result does not re-parse at all, or some
    /// transaction OUTSIDE the batch was found to have moved) is raised as a
    /// plain [`EditError::ParseInvalidAfterEdit`] or [`EditError::Internal`]
    /// instead. On any error `self` is unchanged.
    pub fn add_transactions(
        &mut self,
        transactions: &[Transaction],
        position: InsertPosition,
    ) -> Result<(), EditError> {
        if transactions.is_empty() {
            return Ok(());
        }
        let filled: Vec<Cow<'_, Transaction>> = transactions
            .iter()
            .enumerate()
            .map(|(index, txn)| {
                balancing_leg_written(txn).map_err(|error| EditError::BulkTransaction {
                    index,
                    source: Box::new(error),
                })
            })
            .collect::<Result<_, _>>()?;
        if filled.iter().any(|txn| matches!(txn, Cow::Owned(_))) {
            let filled: Vec<Transaction> = filled.into_iter().map(Cow::into_owned).collect();
            return self.add_transactions(&filled, position);
        }

        // 1. Structural validation for every input, before any rope is
        // touched — mirrors add_transaction's own two checks exactly.
        for (index, txn) in transactions.iter().enumerate() {
            if txn.postings.iter().any(|p| p.amounts.len() > 1) {
                return Err(EditError::BulkTransaction {
                    index,
                    source: Box::new(EditError::Unsupported(
                        "a posting carries multiple commodity amounts".to_string(),
                    )),
                });
            }
            if let Some(imbalance) = imbalance(&txn.postings)? {
                return Err(EditError::BulkTransaction {
                    index,
                    source: Box::new(EditError::Unbalanced(imbalance)),
                });
            }
        }

        // 2. Placement for every input, against the SAME unmodified
        // journal/files — `placement_for` reads only `self.journal`/
        // `self.files`, never mutates, so N calls against the untouched start
        // state are safe and cheap.
        //
        // The date order and each file's line index are built ONCE for the
        // batch: looking both up per transaction scanned every transaction
        // and every char of the destination file per insert, which made
        // posting 5,000 recognition entries into a 200k journal take minutes
        // (the `accrual/post_5k` bench).
        let mut placements: Vec<Placement> = Vec::with_capacity(transactions.len());
        let order = DateOrder::of(&self.journal);
        let mut lines: HashMap<PathBuf, Lines<'_>> = HashMap::new();
        let mut judged: HashMap<PathBuf, bool> = HashMap::new();
        for txn in transactions {
            let body = format_transaction(txn);
            placements.push(
                if position == InsertPosition::Append || self.journal.transactions.is_empty() {
                    self.append_to_main(&body)?
                } else {
                    let (predecessor, successor) =
                        order.neighbors(&self.journal.transactions, &txn.date);
                    if predecessor.is_none() && successor.is_none() {
                        self.append_to_main(&body)?
                    } else {
                        let placement = self.place_between(
                            &txn.date,
                            predecessor,
                            successor,
                            &body,
                            &mut lines,
                        )?;
                        self.keep_in_folder(placement, &body, &mut judged)?
                    }
                },
            );
        }

        self.insert_placed(transactions, &placements, &|_| Ok(()))
    }

    /// How the journal would read without the entries at `gone` and with
    /// `transactions` at the end of its main file, whether or not hledger would
    /// accept that: to say what is wrong when an edit is refused.
    ///
    /// # Errors
    /// [`EditError::ParseInvalidAfterEdit`] when it wouldn't parse, or
    /// [`EditError::TransactionNotFound`].
    pub fn read_with<'a>(
        &self,
        gone: &[Tindex],
        transactions: impl IntoIterator<Item = &'a Transaction>,
    ) -> Result<Journal, EditError> {
        let mut texts = self.rope_texts();
        for (key, candidate) in self.without_all(&self.positions_of(gone)?, false)? {
            texts.insert(self.vault_path_of(&key)?, candidate.to_string());
        }
        let text = texts.entry(self.main.clone()).or_default();
        for txn in transactions {
            text.push_str("\n\n");
            text.push_str(&format_transaction(&*balancing_leg_written(txn)?));
        }
        self.reparse(&texts)
    }

    /// Steps 3 to 6 of [`add_transactions`](Self::add_transactions): write each
    /// of `transactions` where its placement says, in one edit. `check` has the
    /// last word on the journal that makes; when it refuses, `self` is
    /// unchanged.
    fn insert_placed(
        &mut self,
        transactions: &[Transaction],
        placements: &[Placement],
        check: &dyn Fn(&Journal) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        // 3. Group by (file, offset); date-order within each group; build ONE
        // combined insertion per group.
        let groups_by_file = self.build_bulk_groups(transactions, placements)?;

        // 4. Apply per-file, highest-offset-first, against the ORIGINAL
        // ropes; compute every new transaction's FINAL header position
        // analytically (accounting for every other, lower-offset insertion in
        // the same file that will shift it).
        let (candidates, positions) = self.apply_bulk_groups(&groups_by_file, transactions)?;

        // 5. Exactly ONE reparse-and-validate pass for the whole batch.
        let expected = self.journal.transactions.len() + transactions.len();
        let reparsed = self.validate_bulk_with(&candidates, expected, &positions, transactions)?;
        check(&reparsed)?;

        // 6. Commit every touched file + adopt the reparsed journal.
        self.commit_all(candidates, reparsed)
    }

    /// [`add_checkpoints`](Self::add_checkpoints) for one account.
    ///
    /// # Errors
    /// As [`add_checkpoints`](Self::add_checkpoints).
    pub fn add_checkpoint(&mut self, spec: &CheckpointSpec) -> Result<(), EditError> {
        self.add_checkpoints(std::slice::from_ref(spec))
    }

    /// Write the entries that close a statement period for each of `specs`, in
    /// one edit. Tag the postings they are about first: what is written here
    /// has to agree with them.
    ///
    /// hledger checks a balance in date order and, within a day, in the order
    /// it reads the files. So each entry goes after everything of its day, in
    /// the file holding the account's last posting by then, and asserts what
    /// the books hold at that spot. The result is checked as hledger will check
    /// it before anything is kept.
    ///
    /// # Errors
    /// [`EditError::CheckpointRefused`] naming each account whose entry has no
    /// such place (its last posting is in CSV data, outside the journal's
    /// folder, inside an `apply account` block, or is written under a later
    /// date), or whose balance or statement
    /// figure would be wrong there; otherwise as
    /// [`add_transactions`](Self::add_transactions). On any error `self` is
    /// unchanged.
    pub fn add_checkpoints(&mut self, specs: &[CheckpointSpec]) -> Result<(), EditError> {
        if specs.is_empty() {
            return Ok(());
        }
        let tallies = CheckpointTally::of(&self.journal, specs)?;
        let mut entries = Vec::with_capacity(specs.len());
        let mut placements = Vec::with_capacity(specs.len());
        let mut refused = Vec::new();
        let mut lines: HashMap<PathBuf, Lines<'_>> = HashMap::new();
        for (spec, tally) in specs.iter().zip(&tallies) {
            let Some(anchor) = self.checkpoint_anchor(spec, tally) else {
                refused.push(spec.account.0.clone());
                continue;
            };
            // The entry names its account in full, and in there it can't.
            if anchor.account_prefix.is_some() {
                refused.push(spec.account.0.clone());
                continue;
            }
            let style = infer_style(
                &self.journal,
                &spec.commodity,
                tally.balance.normalized().places,
            );
            let entry = checkpoint_entry(
                spec,
                &Amount {
                    commodity: spec.commodity.clone(),
                    quantity: tally.balance,
                    style,
                    cost: None,
                    lot: None,
                    commodity_as_written: None,
                },
            )?;
            if !lines.contains_key(&anchor.source_file) {
                let built = Lines::new(self.rope_for(&anchor.source_file)?);
                lines.insert(anchor.source_file.clone(), built);
            }
            let index = &lines[&anchor.source_file];
            placements.push(self.insert_after(anchor, &format_transaction(&entry), index)?);
            entries.push(entry);
        }
        if !refused.is_empty() {
            return Err(EditError::CheckpointRefused { accounts: refused });
        }
        self.insert_placed(&entries, &placements, &|journal| {
            checkpoints_hold(journal, specs)
        })
    }

    /// Check again that the entries [`add_checkpoints`](Self::add_checkpoints)
    /// wrote for `specs` pass, after an edit that moved them.
    ///
    /// # Errors
    /// [`EditError::CheckpointRefused`] naming each account whose entry
    /// doesn't.
    pub fn verify_checkpoints(&self, specs: &[CheckpointSpec]) -> Result<(), EditError> {
        checkpoints_hold(&self.journal, specs)
    }

    /// The entry `spec`'s would go under, when that is inside an `apply
    /// account` block and so [`add_checkpoints`](Self::add_checkpoints) refuses.
    pub(crate) fn checkpoint_under_apply_account(
        &self,
        spec: &CheckpointSpec,
    ) -> Option<&Transaction> {
        let tallies = CheckpointTally::of(&self.journal, std::slice::from_ref(spec)).ok()?;
        self.checkpoint_anchor(spec, tallies.first()?)
            .filter(|anchor| anchor.account_prefix.is_some())
    }

    /// The transaction `spec`'s entry goes under: the last of its day in the
    /// file of the account's last posting. `None` when there is no spot in that
    /// file that comes after all of the day's postings.
    fn checkpoint_anchor(
        &self,
        spec: &CheckpointSpec,
        tally: &CheckpointTally,
    ) -> Option<&Transaction> {
        let transactions = &self.journal.transactions;
        let last = &transactions[tally.last?];
        if self.journal.is_from_csv(last) || self.key_outside_folder(&last.source_file) {
            return None;
        }
        let (at, by_date) = transactions
            .iter()
            .enumerate()
            .filter(|(_, txn)| txn.source_file == last.source_file && txn.date <= spec.date)
            .max_by(|(_, a), (_, b)| a.date.cmp(&b.date))?;
        let anchor = match tally.same_day {
            Some(position) if position > at => {
                let same_day = &transactions[position];
                if same_day.source_file == last.source_file {
                    same_day
                } else {
                    last
                }
            }
            _ => by_date,
        };
        (anchor.date <= spec.date).then_some(anchor)
    }

    /// Group `placements` (one per `transactions[i]`, same order) by the
    /// (file, offset) they resolved to, and build ONE combined insertion per
    /// group: the group's members sorted by date ascending, chained together
    /// exactly as N sequential single inserts at that position would read.
    ///
    /// # Why grouping by (file, offset) is exactly "the same gap"
    /// [`placement_for`](Self::placement_for)'s offset depends only on the
    /// anchor (predecessor/successor) it chose, never on the transaction's own
    /// body — so two transactions land at the identical (file, offset) EXACTLY
    /// when they resolved to the identical anchor, i.e. the identical textual
    /// gap. (In principle a different anchor could numerically coincide at the
    /// same offset in a contrived journal; treating that as "the same gap"
    /// too is still correct — it just means both really do insert at the
    /// identical position.)
    ///
    /// # Chaining N single-insert bodies into one
    /// Reading [`insert_after`](Self::insert_after)/[`insert_before`](Self::insert_before)/
    /// [`append_to_main`](Self::append_to_main): for a SINGLE transaction, exactly
    /// one of two shapes results —
    /// - **insert_after (not at EOF) / append-like (EOF or [`append_to_main`](Self::append_to_main)):**
    ///   `insertion.body` is the transaction's OWN formatted body, unchanged
    ///   (`prefix` supplies the separating blank).
    /// - **insert_before:** `insertion.body` is the transaction's own body PLUS
    ///   one extra trailing terminator (`prefix` is empty; the extra
    ///   terminator IS the separating blank before the untouched successor).
    ///
    /// Chaining a sorted group of `k` transactions therefore needs: for every
    /// member EXCEPT the last, its own formatted body plus one glue terminator
    /// (opening the blank line before the next member); for the LAST member,
    /// its own SINGLE-insert `insertion.body` exactly as
    /// [`placement_for`](Self::placement_for) computed it — which already
    /// carries the correct trailing shape (nothing extra for
    /// insert_after/append-like, one extra terminator for insert_before) for
    /// whatever sits immediately after the group. This was verified by hand
    /// against sequential single-inserts for both shapes and
    /// is proven by `bulk_add_matches_sequential_add_in_the_same_gap_regardless_of_input_order`
    /// and `bulk_add_handles_insert_before_and_append_style_groups_in_the_same_call`
    /// in `tests/edit.rs`.
    fn build_bulk_groups(
        &self,
        transactions: &[Transaction],
        placements: &[Placement],
    ) -> Result<HashMap<PathBuf, Vec<BulkGroup>>, EditError> {
        let mut by_key: HashMap<(PathBuf, usize), Vec<usize>> = HashMap::new();
        for (index, placement) in placements.iter().enumerate() {
            by_key
                .entry((placement.file_key.clone(), placement.insertion.offset))
                .or_default()
                .push(index);
        }

        let mut by_file: HashMap<PathBuf, Vec<BulkGroup>> = HashMap::new();
        let mut terminators: HashMap<PathBuf, &'static str> = HashMap::new();
        for ((file_key, offset), mut indices) in by_key {
            // Date-ascending, stable — a same-date tie keeps the input
            // batch's own relative order, same spirit as `placement_for`'s
            // own tie-breaks elsewhere in this file.
            indices.sort_by(|&a, &b| {
                transactions[a]
                    .date
                    .as_str()
                    .cmp(transactions[b].date.as_str())
            });

            let prefix = placements[indices[0]].insertion.prefix.clone();
            let terminator = match terminators.get(&file_key) {
                Some(terminator) => *terminator,
                None => {
                    let found = dominant_terminator(self.rope_for(&file_key)?);
                    terminators.insert(file_key.clone(), found);
                    found
                }
            };
            let mut text = prefix.clone();
            let mut members = Vec::with_capacity(indices.len());
            let mut cursor = prefix.chars().count();
            for (pos, &txn_idx) in indices.iter().enumerate() {
                members.push((txn_idx, cursor));
                if pos + 1 == indices.len() {
                    let body = &placements[txn_idx].insertion.body;
                    text.push_str(body);
                    cursor += body.chars().count();
                } else {
                    let plain = with_line_terminator(
                        &format_transaction(&transactions[txn_idx]),
                        terminator,
                    );
                    text.push_str(&plain);
                    text.push_str(terminator);
                    cursor += plain.chars().count() + terminator.chars().count();
                }
            }
            let len = text.chars().count();
            by_file.entry(file_key).or_default().push(BulkGroup {
                offset,
                text,
                len,
                members,
            });
        }
        Ok(by_file)
    }

    /// Apply every file's [`BulkGroup`]s to a clone of that file's ORIGINAL
    /// rope, and compute each new transaction's FINAL header char offset in
    /// the resulting candidate rope.
    ///
    /// # Applying highest-offset-first
    /// Every group's `offset` was computed against the SAME original,
    /// unmodified rope (step 2 of [`add_transactions`](Self::add_transactions)).
    /// Splicing a file's groups in DESCENDING offset order means each
    /// splice's own insertion point is never invalidated by one applied
    /// before it — a lower-offset splice shifts everything after it,
    /// including every already-applied (higher-offset) splice, but never
    /// moves anything BEFORE its own insertion point, which is exactly where
    /// every not-yet-applied (lower-offset) splice's own offset lives.
    ///
    /// # The analytical position (not read back from the rope)
    /// A group's own inserted text sits at exactly `offset` only until a
    /// LOWER-offset group is spliced in ahead of it, which shifts it right by
    /// that group's length. So a group's FINAL position is `offset + (sum of
    /// the `len` of every other group in the same file with a STRICTLY LOWER
    /// offset)`. Computed here directly (ascending offset, running prefix
    /// sum) rather than by re-scanning the mutated rope, which would cost
    /// another full pass per file.
    fn apply_bulk_groups(
        &self,
        groups_by_file: &HashMap<PathBuf, Vec<BulkGroup>>,
        transactions: &[Transaction],
    ) -> Result<(BulkCandidates, BulkPositions), EditError> {
        let mut candidates: BulkCandidates = HashMap::new();
        let mut positions: BulkPositions = vec![(PathBuf::new(), 0); transactions.len()];

        for (file_key, groups) in groups_by_file {
            // Ascending, for the analytical final-position prefix sum.
            let mut ascending: Vec<&BulkGroup> = groups.iter().collect();
            ascending.sort_by_key(|g| g.offset);
            let mut shift = 0usize;
            for group in &ascending {
                for &(txn_idx, local_offset) in &group.members {
                    positions[txn_idx] = (file_key.clone(), group.offset + shift + local_offset);
                }
                shift += group.len;
            }

            // Descending, to splice the rope itself safely.
            let mut candidate = self.rope_for(file_key)?.clone();
            let mut descending: Vec<&BulkGroup> = groups.iter().collect();
            descending.sort_by_key(|g| std::cmp::Reverse(g.offset));
            for group in descending {
                candidate.insert(group.offset, &group.text);
            }
            candidates.insert(file_key.clone(), candidate);
        }
        Ok((candidates, positions))
    }

    /// The bulk-path analogue of [`validate_with`](Self::validate_with):
    /// reparse the whole journal ONCE with every touched file's `candidates`
    /// rope substituted in, then prove the edit did EXACTLY what was asked —
    /// generalizing [`validate_with`](Self::validate_with)'s three checks from
    /// "one transaction may have changed" to "exactly these N new
    /// transactions, and nothing else".
    ///
    /// `positions[i]` is `transactions[i]`'s computed `(file, header char
    /// offset)` in that file's CANDIDATE rope, from
    /// [`apply_bulk_groups`](Self::apply_bulk_groups).
    ///
    /// # What is checked
    /// 1. **The count** is `expected` (`original + N`), as
    ///    [`validate_with`](Self::validate_with) checks 1-for-1.
    /// 2. **Every one of the N new transactions balances and round-trips.**
    ///    Each is located in the reparsed journal by (file, header line) —
    ///    generalizing [`locate_in_file`] to N known locations instead of
    ///    one — and checked with the SAME [`is_balanced`]/
    ///    [`transactions_equivalent`] guards [`add_transaction`](Self::add_transaction)
    ///    applies to its own one new transaction. A failure here is
    ///    attributable to that ONE input transaction, so it is raised as
    ///    [`EditError::BulkTransaction`].
    /// 3. **Every OTHER transaction is byte-identical to before.** Rather than
    ///    [`check_single_change`]'s prefix/suffix scan (built for "at most
    ///    one changed, and it could be anywhere in that one gap" — an
    ///    assumption that does not generalize to N insertions scattered
    ///    across possibly-many gaps), the N reparsed transactions located in
    ///    step 2 are removed from the reparsed sequence AT THEIR KNOWN
    ///    reparsed indices; what remains is compared, element for element, IN
    ///    ORDER, against the pre-edit sequence. This is simpler to reason
    ///    about than a generalized prefix/suffix scan and just as strong: the
    ///    parser visits every file in the same deterministic order it always
    ///    does, so removing exactly the N known-new entries must leave the
    ///    original sequence, in the original order, if — and only if —
    ///    nothing else moved. A mismatch here cannot be pinned on one
    ///    transaction (it means something OUTSIDE the batch changed), so it is
    ///    raised as a plain [`EditError::Internal`].
    /// 4. **No new unbalanced transaction anywhere**, via the existing,
    ///    already whole-journal-scoped [`check_no_new_imbalance`] — unchanged,
    ///    and correct as-is: it compares SETS of imbalance keys between the
    ///    before and after journals and does not care whether one or several
    ///    transactions were added.
    ///
    /// `self` is never mutated here; on success the caller adopts
    /// `candidates` and the returned [`Journal`] (mirroring
    /// [`commit`](Self::commit)'s role for the singular path).
    fn validate_bulk_with(
        &self,
        candidates: &BulkCandidates,
        expected: usize,
        positions: &BulkPositions,
        inputs: &[Transaction],
    ) -> Result<Journal, EditError> {
        let mut texts = self.rope_texts();
        let mut replaced = HashMap::new();
        for (key, candidate) in candidates {
            let path = self.vault_path_of(key)?;
            if let Some(old) = texts.insert(path.clone(), candidate.to_string()) {
                replaced.insert(path, old);
            }
        }
        let before = transaction_sources(&self.journal, &self.text_before(&texts, &replaced))?;
        #[cfg(test)]
        BULK_REPARSE_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let reparsed = self.reparse(&texts)?;
        if reparsed.transactions.len() != expected {
            return Err(EditError::Internal(format!(
                "expected {expected} transactions after the bulk edit, found {}",
                reparsed.transactions.len()
            )));
        }

        let after = transaction_sources(&reparsed, &self.text_of(&texts))?;

        // Locate each of the N new transactions by (file, header line), and
        // check it balances and round-trips — attributable per-transaction.
        // Indexed once: a scan per new transaction (of the file's chars, and
        // of the reparsed journal) was quadratic in a large batch.
        let mut line_index: HashMap<&PathBuf, Lines<'_>> = HashMap::new();
        let by_header: HashMap<(&Path, u32), usize> = reparsed
            .transactions
            .iter()
            .enumerate()
            .map(|(at, t)| ((t.source_file.as_path(), t.source_span.0.line), at))
            .collect();
        let mut new_reparsed_indices: Vec<usize> = Vec::with_capacity(inputs.len());
        for (batch_index, (file_key, header_char)) in positions.iter().enumerate() {
            let candidate_rope = candidates.get(file_key).ok_or_else(|| {
                EditError::Internal(format!(
                    "no candidate rope recorded for {}",
                    file_key.display()
                ))
            })?;
            let line0 = line_index
                .entry(file_key)
                .or_insert_with(|| Lines::new(candidate_rope))
                .char_to_line(*header_char)?;
            let line1 = u32::try_from(line0 + 1)
                .map_err(|_| EditError::Internal("line index overflow".into()))?;
            let (reparsed_index, located) = by_header
                .get(&(file_key.as_path(), line1))
                .map(|&at| (at, &reparsed.transactions[at]))
                .ok_or_else(|| {
                    EditError::Internal(format!(
                        "could not locate new transaction {batch_index} of the batch after the bulk edit"
                    ))
                })?;
            if let Some(imbalance) = imbalance(&located.postings)? {
                return Err(EditError::BulkTransaction {
                    index: batch_index,
                    source: Box::new(EditError::Unbalanced(imbalance)),
                });
            }
            if let Some(difference) = transaction_difference(&inputs[batch_index], located) {
                return Err(EditError::BulkTransaction {
                    index: batch_index,
                    source: Box::new(EditError::RoundTripMismatch(Some(difference))),
                });
            }
            new_reparsed_indices.push(reparsed_index);
        }

        // Every OTHER transaction — remove the N known-new entries at their
        // known reparsed indices and diff what remains against `before`.
        let new_set: std::collections::HashSet<usize> =
            new_reparsed_indices.iter().copied().collect();
        if new_set.len() != inputs.len() {
            return Err(EditError::Internal(
                "two or more new transactions resolved to the same position after the bulk edit"
                    .to_string(),
            ));
        }
        let remaining: Vec<&TxnSource<'_>> = after
            .iter()
            .enumerate()
            .filter(|(index, _)| !new_set.contains(index))
            .map(|(_, source)| source)
            .collect();
        let unchanged = remaining.len() == before.len()
            && remaining.iter().zip(&before).all(|(after, before)| {
                after.0 == before.0 && strip_terminator(after.1) == strip_terminator(before.1)
            });
        if !unchanged {
            return Err(EditError::Internal(
                "the bulk edit changed a transaction outside the batch; only the new \
                 transactions may change"
                    .to_string(),
            ));
        }

        check_no_new_imbalance(&self.journal, &before, &reparsed, &after)?;
        check_no_new_strict_finding(&self.journal, &reparsed)?;
        Ok(reparsed)
    }

    /// Change **only** the description of the transaction with `index`.
    ///
    /// Rewrites just the transaction's header line (`source_span.0.line`) with a
    /// header rebuilt from the transaction carrying `new_description` — same
    /// date, status, code, and trailing `; comment`. Every posting line below
    /// (accounts, amounts, comments, and whitespace) is left byte-identical, and
    /// the header line's own terminator is preserved. The mutated text is
    /// re-parsed to validate; the edit is refused (with `self` untouched) unless
    /// the re-parsed transaction's description is exactly `new_description`, so a
    /// `;` (or other separator) smuggled into the text cannot silently change the
    /// transaction's meaning.
    ///
    /// # Errors
    /// [`EditError::TransactionNotFound`], [`EditError::ParseInvalidAfterEdit`],
    /// [`EditError::RoundTripMismatch`], or [`EditError::Internal`].
    pub fn set_description(
        &mut self,
        index: Tindex,
        new_description: &str,
    ) -> Result<(), EditError> {
        let (source_file, header_line0, mut rebuilt) = {
            let txn = self
                .find_transaction(index)
                .ok_or(EditError::TransactionNotFound(index.0))?;
            (
                txn.source_file.clone(),
                txn.source_span.0.line.saturating_sub(1) as usize,
                txn.clone(),
            )
        };
        rebuilt.description = new_description.to_string();

        let rope = self.rope_for(&source_file)?;
        let lines = Lines::new(rope);
        let (start, content_end) = lines.content_range(header_line0)?;
        let new_header = rebuild_header(&rebuilt, &lines, header_line0)?;
        let expected = self.journal.transactions.len();
        let mut candidate = rope.clone();
        candidate.remove(start..content_end);
        candidate.insert(start, &new_header);
        let reparsed = self.validate_with(&source_file, &candidate, expected)?;

        // The reparse reassigns file-order indices, but a header-only rewrite adds
        // or removes no lines and moves no transaction, so the target keeps its
        // `tindex`. Guard that its description round-tripped exactly.
        let updated = reparsed
            .transactions
            .iter()
            .find(|t| t.index == index)
            .ok_or_else(|| {
                EditError::Internal("edited transaction not found after reparse".into())
            })?;
        // The dates are carried across as the user's own bytes, so a mismatch
        // here would mean the rewrite landed on the wrong line.
        if updated.description != new_description
            || updated.date != rebuilt.date
            || updated.date2 != rebuilt.date2
        {
            return Err(EditError::RoundTripMismatch(None));
        }

        self.commit(&source_file, candidate, reparsed)
    }

    /// Change **only** the clearing status of the transaction with `index`.
    ///
    /// Rewrites just the transaction's header line (`source_span.0.line`) with a
    /// header rebuilt from the transaction carrying `status` — same date,
    /// secondary date, code, description, and trailing `; comment`. Every posting
    /// line below (accounts, amounts, comments, and whitespace) is left
    /// byte-identical, and the header line's own terminator is preserved.
    /// [`Status::Unmarked`] removes any `*`/`!` marker; [`Status::Cleared`] /
    /// [`Status::Pending`] add or change it. The mutated text is re-parsed to
    /// validate; the edit is refused (with `self` untouched) unless the re-parsed
    /// transaction's status is exactly `status`.
    ///
    /// # Errors
    /// [`EditError::TransactionNotFound`], [`EditError::ParseInvalidAfterEdit`],
    /// [`EditError::RoundTripMismatch`], or [`EditError::Internal`].
    pub fn set_status(&mut self, index: Tindex, status: Status) -> Result<(), EditError> {
        let (source_file, header_line0, mut rebuilt) = {
            let txn = self
                .find_transaction(index)
                .ok_or(EditError::TransactionNotFound(index.0))?;
            (
                txn.source_file.clone(),
                txn.source_span.0.line.saturating_sub(1) as usize,
                txn.clone(),
            )
        };
        rebuilt.status = status;

        let rope = self.rope_for(&source_file)?;
        let lines = Lines::new(rope);
        let (start, content_end) = lines.content_range(header_line0)?;
        let new_header = rebuild_header(&rebuilt, &lines, header_line0)?;
        let expected = self.journal.transactions.len();
        let mut candidate = rope.clone();
        candidate.remove(start..content_end);
        candidate.insert(start, &new_header);
        let reparsed = self.validate_with(&source_file, &candidate, expected)?;

        // A header-only rewrite adds or removes no lines and moves no transaction,
        // so the target keeps its `tindex`. Guard that its status round-tripped
        // exactly (a marker smuggled into the description can't silently apply).
        let updated = reparsed
            .transactions
            .iter()
            .find(|t| t.index == index)
            .ok_or_else(|| {
                EditError::Internal("edited transaction not found after reparse".into())
            })?;
        if updated.status != status
            || updated.date != rebuilt.date
            || updated.date2 != rebuilt.date2
        {
            return Err(EditError::RoundTripMismatch(None));
        }

        self.commit(&source_file, candidate, reparsed)
    }

    /// Change **only** the account of the `posting_index`-th posting of the
    /// transaction with `index`.
    ///
    /// Replaces just the account token on that posting's source line, preserving
    /// the line's indentation, any `*`/`!` posting status marker, the amount,
    /// balance assertion, trailing comment, and the exact whitespace between them
    /// (only the account name's characters change, so the amount column may shift
    /// but no other byte moves).
    ///
    /// # Locating the posting line
    /// Postings carry no stored source line, so the line is found by scanning the
    /// transaction's span and taking the `posting_index`-th **posting line** —
    /// an indented, non-blank line whose first non-whitespace character is not
    /// `;` (mirroring the parser, which treats every such line in a transaction
    /// body as a posting and skips `;` comment lines). On that line the current
    /// account name is then located as the first substring after the indentation
    /// and status marker (skipping a leading `(`/`[` virtual bracket), and only
    /// those characters are replaced.
    ///
    /// Both names are spelled as the entry's lines spell them ([`Spelling`]):
    /// inside `apply account` without the parent, and an account another line
    /// of the entry already writes under an alias with that alias.
    ///
    /// ## Limitation with duplicate accounts
    /// The account is mapped to its line by **ordinal position** (the Nth posting
    /// line is the Nth posting), which is correct as long as each posting occupies
    /// exactly one line (always true for parsed postings). The current-account
    /// text match is only a corroborating guard: if a transaction has two postings
    /// with the *same* account name, that guard cannot distinguish them, but the
    /// positional mapping still selects the right line.
    ///
    /// # Errors
    /// [`EditError::TransactionNotFound`], [`EditError::PostingNotFound`],
    /// [`EditError::ParseInvalidAfterEdit`], [`EditError::RoundTripMismatch`], or
    /// [`EditError::Internal`]. On any error `self` is unchanged.
    pub fn set_posting_account(
        &mut self,
        index: Tindex,
        posting_index: usize,
        new_account: &str,
    ) -> Result<(), EditError> {
        let (source_file, header_line0, scan_end0, current_account, spelled) = {
            let txn = self
                .find_transaction(index)
                .ok_or(EditError::TransactionNotFound(index.0))?;
            let posting = txn
                .postings
                .get(posting_index)
                .ok_or(EditError::PostingNotFound {
                    txn: index.0,
                    posting: posting_index,
                })?;
            // The line writes the account as written (inside `apply account`,
            // or under an alias), and so must the new one ([`Spelling`]).
            (
                txn.source_file.clone(),
                txn.source_span.0.line.saturating_sub(1) as usize,
                txn.source_span.1.line.saturating_sub(1) as usize,
                posting
                    .account_as_written
                    .clone()
                    .unwrap_or_else(|| posting.account.0.clone()),
                Spelling::of(txn).account(new_account, None)?,
            )
        };
        let rope = self.rope_for(&source_file)?;
        let lines = Lines::new(rope);
        let line0 =
            nth_posting_line(&lines, header_line0, scan_end0, posting_index).ok_or_else(|| {
                EditError::Internal(format!(
                    "could not locate posting #{posting_index} of transaction #{} in {}",
                    index.0,
                    source_file.display()
                ))
            })?;
        let (start, end) = locate_account_token(&lines, line0, &current_account)?;

        let expected = self.journal.transactions.len();
        let mut candidate = rope.clone();
        candidate.remove(start..end);
        candidate.insert(start, &spelled);
        let reparsed = self.validate_with(&source_file, &candidate, expected)?;

        // Same-count, same-order reparse ⇒ the target keeps its `tindex` and
        // posting order; guard that the account round-tripped exactly.
        let updated = reparsed
            .transactions
            .iter()
            .find(|t| t.index == index)
            .and_then(|t| t.postings.get(posting_index))
            .ok_or_else(|| EditError::Internal("edited posting not found after reparse".into()))?;
        if let Some(difference) = Mismatch::of(
            Some(posting_index),
            "account",
            new_account,
            updated.account.0.as_str(),
            quoted,
        ) {
            return Err(EditError::RoundTripMismatch(Some(difference)));
        }

        self.commit(&source_file, candidate, reparsed)
    }

    /// Replace the whole transaction with `index` **in place** with `txn`.
    ///
    /// Every posting is written as `txn` gives it: one with no
    /// amount is written blank, so the parser infers it again, and one with an
    /// amount is written with it — even on a leg the file used to leave blank,
    /// because a caller that sends an amount there is saying the user typed
    /// it. A caller holding a fully-explicit copy of the parsed transaction
    /// (the inferred values filled in) blanks the inferred legs first with
    /// [`with_elisions_restored`](Self::with_elisions_restored), or reads
    /// [`Posting::elided`] itself.
    ///
    /// The transaction's `source_span` (header through last posting, inclusive of
    /// their trailing newlines) is replaced with [`format_transaction`]`(txn)` at
    /// the same file position, so every neighbor's source text stays
    /// byte-identical. Because `format_transaction` emits each posting's `comment`
    /// (and the header comment), a full replace built from a comment-carrying
    /// [`Transaction`] does not drop comments.
    ///
    /// Like [`add_transaction`](Self::add_transaction) this rejects a posting with
    /// multiple commodity amounts, requires the transaction to balance, re-parses
    /// to validate, and guards that the re-parsed transaction round-trips to the
    /// intended value. On any error `self` is unchanged.
    ///
    /// # Errors
    /// [`EditError::TransactionNotFound`], [`EditError::Unbalanced`],
    /// [`EditError::Unsupported`], [`EditError::ParseInvalidAfterEdit`],
    /// [`EditError::RoundTripMismatch`], or [`EditError::Internal`].
    pub fn replace_transaction(
        &mut self,
        index: Tindex,
        txn: &Transaction,
    ) -> Result<(), EditError> {
        self.replace_transaction_as(index, txn, false)
    }

    /// [`replace_transaction`](Self::replace_transaction) for a client that
    /// states every lot ([`EditOp::ReplaceWithLots`]): each lot is settled for
    /// writing ([`crate::lot_writer::settle_lots`]) and none is put back from
    /// the old text.
    ///
    /// # Errors
    /// As [`replace_transaction`](Self::replace_transaction), and
    /// [`EditError::Unsupported`] for a lot that cannot be written.
    pub fn replace_transaction_with_lots(
        &mut self,
        index: Tindex,
        txn: &Transaction,
    ) -> Result<(), EditError> {
        let existing = self
            .find_transaction(index)
            .ok_or(EditError::TransactionNotFound(index.0))?;
        let settled = crate::lot_writer::settle_lots(&self.journal, Some(existing), txn)
            .map_err(|error| EditError::Unsupported(error.to_string()))?
            .into_owned();
        self.replace_transaction_as(index, &settled, true)
    }

    fn replace_transaction_as(
        &mut self,
        index: Tindex,
        txn: &Transaction,
        lots_as_given: bool,
    ) -> Result<(), EditError> {
        if txn.postings.iter().any(|p| p.amounts.len() > 1) {
            return Err(EditError::Unsupported(
                "a posting carries multiple commodity amounts".to_string(),
            ));
        }
        require_balanced_in(&self.journal, txn)?;
        let (source_file, start, end, txn, text) = {
            let existing = self
                .find_transaction(index)
                .ok_or(EditError::TransactionNotFound(index.0))?;
            let rope = self.rope_for(&existing.source_file)?;
            let lines = Lines::new(rope);
            let (start, end) = txn_char_range(&lines, existing)?;
            let written = written_postings(existing);
            let txn = match restore_lots(&written, &txn.postings) {
                Some(postings) if !lots_as_given => Cow::Owned(Transaction {
                    postings,
                    ..txn.clone()
                }),
                _ => Cow::Borrowed(txn),
            };
            if !lots_as_given {
                refuse_lot_loss(&written, &txn.postings)?;
            }
            require_balanced_in(&self.journal, &txn)?;
            let old = rope.slice(start..end).to_string();
            let text = render_replacement(existing, &old, &txn)?;
            (existing.source_file.clone(), start, end, txn, text)
        };

        let rope = self.rope_for(&source_file)?;
        let body = with_line_terminator(&text, dominant_terminator(rope));
        let expected = self.journal.transactions.len();
        let mut candidate = rope.clone();
        candidate.remove(start..end);
        candidate.insert(start, &body);
        let reparsed = self.validate_with(&source_file, &candidate, expected)?;

        // The replacement header starts at `start`; locate the transaction now on
        // that line IN ITS FILE and apply the same balance + round-trip guards as
        // an add.
        let replaced = locate_in_file(&candidate, &reparsed, &source_file, start)?;
        require_balanced_in(&reparsed, replaced)?;
        if let Some(difference) = transaction_difference(&txn, replaced) {
            return Err(EditError::RoundTripMismatch(Some(difference)));
        }

        self.commit(&source_file, candidate, reparsed)
    }

    /// `txn` with the amount cleared on each posting that the CURRENT
    /// transaction with `index` writes blank ([`Posting::elided`]), for a
    /// caller that rebuilt a fully-explicit copy of it — every inferred value
    /// filled in — and wants [`replace_transaction`](Self::replace_transaction)
    /// to keep those legs auto-balancing. `txn` itself when there is no such
    /// transaction or nothing to clear.
    ///
    /// # Why this is safe
    /// A posting is cleared only when `txn` balances ([`is_balanced`]: every
    /// commodity in the group sums to exactly zero), the posting count is
    /// unchanged (so position `i` still names the same leg), the group has no
    /// blank posting already, and exactly one posting of the group was elided.
    /// Blanking that one leg re-infers the identical value on the next parse.
    /// Any ambiguity leaves the amounts explicit — the status quo, never a guess.
    #[must_use]
    pub fn with_elisions_restored<'t>(
        &self,
        index: Tindex,
        txn: &'t Transaction,
    ) -> Cow<'t, Transaction> {
        let Some(existing) = self.find_transaction(index) else {
            return Cow::Borrowed(txn);
        };
        if !is_balanced(&txn.postings).unwrap_or(false) {
            return Cow::Borrowed(txn);
        }
        let elided: Vec<bool> = existing
            .postings
            .iter()
            .filter(|posting| posting.generated.is_none())
            .map(|posting| posting.elided)
            .collect();
        restore_elisions(txn, &elided)
    }

    /// The [`Fingerprint`] of the exact source text of the transaction with
    /// `index` (what [`transaction_source`](Self::transaction_source) returns),
    /// or `None` if there is no such transaction.
    ///
    /// A client echoes it back to [`apply_batch`](Self::apply_batch) to prove it
    /// is editing the transaction it was shown: any byte of it changing —
    /// another tab's save, an external editor — changes the fingerprint.
    ///
    /// An entry made from included CSV data has no journal text; its
    /// fingerprint is of the row it came from, so an edit gets as far as the
    /// refusal that says so ([`EditError::FromCsv`]).
    #[must_use]
    pub fn transaction_fingerprint(&self, index: Tindex) -> Option<Fingerprint> {
        self.transaction_fingerprints(&[index]).pop().flatten()
    }

    /// [`transaction_fingerprint`](Self::transaction_fingerprint) for many
    /// transactions at once, in `indices` order.
    ///
    /// Each file's line index is built once rather than once per transaction —
    /// a review queue fingerprints 50 or 100 transactions of a file that may
    /// hold 200k.
    #[must_use]
    pub fn transaction_fingerprints(&self, indices: &[Tindex]) -> Vec<Option<Fingerprint>> {
        let mut lines_by_file: HashMap<&Path, Lines<'_>> = HashMap::new();
        indices
            .iter()
            .map(|&index| {
                let txn = self.journal.transactions.get(self.position_of(index)?)?;
                if self.journal.is_from_csv(txn) {
                    let row = format!("{}:{}", txn.source_file.display(), txn.source_span.0.line);
                    return Some(Fingerprint::of_bytes(row.as_bytes()));
                }
                let rope = self.rope_for(&txn.source_file).ok()?;
                let lines = lines_by_file
                    .entry(txn.source_file.as_path())
                    .or_insert_with(|| Lines::new(rope));
                let (start, end) = txn_char_range(lines, txn).ok()?;
                Some(Fingerprint::of_bytes(
                    rope.slice(start..end).to_string().as_bytes(),
                ))
            })
            .collect()
    }

    /// Set (`Some`) or remove (`None`) the tag `name` on the transaction with
    /// `index`, rewriting only the comment it lives in.
    ///
    /// - An existing tag is rewritten where it sits — on the header's same-line
    ///   comment or on an indented `;` line above the first posting — with its
    ///   own spacing kept; see [`upsert_tag`] for the comma rules.
    /// - A new tag joins the header's comment, or starts one written as exactly
    ///   `"  ; "` after the header text.
    /// - `None` removes every occurrence, with its separator. A comment (or a
    ///   continuation line) left empty is removed whole.
    ///
    /// Nothing else in the transaction moves: an elided amount stays elided.
    /// The result is re-parsed, and refused unless the tag reads back exactly
    /// as asked and every other tag is untouched.
    ///
    /// # Errors
    /// [`EditError::TransactionNotFound`], [`EditError::Unsupported`] for a
    /// name or value hledger could not read back (a comma, a line break,
    /// whitespace in the name), [`EditError::ParseInvalidAfterEdit`],
    /// [`EditError::RoundTripMismatch`], or [`EditError::Internal`]. On any
    /// error `self` is unchanged.
    pub fn set_txn_tag(
        &mut self,
        index: Tindex,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), EditError> {
        self.apply_one(
            index,
            EditOp::SetTxnTag {
                name: name.to_string(),
                value: value.map(str::to_string),
            },
        )
    }

    /// Add `name:value` to the transaction with `index` as one more tag,
    /// keeping every value the tag already has
    /// ([`EditOp::AddTxnTagValue`]); a no-op when that value is present.
    ///
    /// # Errors
    /// As [`set_txn_tag`](Self::set_txn_tag).
    pub fn add_txn_tag_value(
        &mut self,
        index: Tindex,
        name: &str,
        value: &str,
    ) -> Result<(), EditError> {
        self.apply_one(
            index,
            EditOp::AddTxnTagValue {
                name: name.to_string(),
                value: value.to_string(),
            },
        )
    }

    /// Replace the FREE TEXT of the whole transaction comment with `text`,
    /// keeping every tag on the line it is on.
    ///
    /// The transaction comment is the header's same-line comment plus the
    /// indented `;` lines above the first posting. Its free text is, per line,
    /// the comma segments that are not tags; lines with none are not part of
    /// it. `text` is that free text, one line per line (`\n` or `\r\n`;
    /// lines are trimmed and blank ones dropped):
    ///
    /// - the lines that have free text are rewritten in order, each keeping
    ///   its tags after the text, its `;` and the spacing after it; a line
    ///   whose free text already reads as asked is left byte for byte;
    /// - extra lines of `text` become new `; text` lines after the last line
    ///   of the comment, indented like its other `;` lines (or the first
    ///   posting) and ended with the file's own line terminator;
    /// - a line whose text is no longer wanted keeps only its tags, and with
    ///   none it goes: a continuation line is deleted, the header drops its
    ///   `;` and the gap before it;
    /// - with no free text anywhere yet, the first line joins the header's
    ///   comment ahead of its tags (or starts one written `"  ; text"`).
    ///
    /// Nothing else moves: the postings and their comments are untouched.
    ///
    /// # Errors
    /// As [`set_txn_tag`](Self::set_txn_tag); a line hledger would read as a
    /// tag (`note: x`) or holding a bare `\r` is [`EditError::Unsupported`].
    pub fn set_txn_comment(&mut self, index: Tindex, text: &str) -> Result<(), EditError> {
        self.apply_one(index, EditOp::SetTxnComment(text.to_string()))
    }

    /// Set (`Some`) or remove (`None`) the tag `name` on the `posting`-th
    /// WRITTEN posting of the transaction with `index`, rewriting
    /// only that posting's comment — its same-line comment and the `;` lines
    /// under it.
    ///
    /// - An existing tag is rewritten where it sits, with its own spacing;
    ///   any further occurrences of it on the posting are removed, so exactly
    ///   one value is left.
    /// - A new tag joins the posting's same-line comment, or starts one
    ///   written as exactly `"  ; "` after the posting text.
    /// - `None` removes every occurrence, with its separator. A same-line
    ///   comment left empty loses its `;` and the gap before it; a `;` line
    ///   left empty is removed whole.
    ///
    /// Nothing else moves: an elided amount stays elided. The result is
    /// re-parsed and refused unless the posting's tags read back as asked,
    /// every other tag and the comment's free text are untouched.
    ///
    /// # Errors
    /// As [`set_txn_tag`](Self::set_txn_tag), plus
    /// [`EditError::PostingNotFound`] for a posting the file does not write.
    pub fn set_posting_tag(
        &mut self,
        index: Tindex,
        posting: usize,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), EditError> {
        self.apply_one(
            index,
            EditOp::SetPostingTag {
                posting,
                name: name.to_string(),
                value: value.map(str::to_string),
            },
        )
    }

    /// Add `name:value` to the `posting`-th WRITTEN posting
    /// ([`EditOp::AddPostingTagValue`]); a no-op when that value is present.
    ///
    /// # Errors
    /// As [`set_posting_tag`](Self::set_posting_tag).
    pub fn add_posting_tag_value(
        &mut self,
        index: Tindex,
        posting: usize,
        name: &str,
        value: &str,
    ) -> Result<(), EditError> {
        self.apply_one(
            index,
            EditOp::AddPostingTagValue {
                posting,
                name: name.to_string(),
                value: value.to_string(),
            },
        )
    }

    /// Remove `name:value` from the `posting`-th WRITTEN posting
    /// ([`EditOp::RemovePostingTagValue`]), leaving other values of the tag.
    ///
    /// # Errors
    /// As [`set_posting_tag`](Self::set_posting_tag).
    pub fn remove_posting_tag_value(
        &mut self,
        index: Tindex,
        posting: usize,
        name: &str,
        value: &str,
    ) -> Result<(), EditError> {
        self.apply_one(
            index,
            EditOp::RemovePostingTagValue {
                posting,
                name: name.to_string(),
                value: value.to_string(),
            },
        )
    }

    /// One op on one transaction, with no fingerprint to check, reporting the
    /// failure itself rather than a [`EditError::BulkTransaction`] of one.
    fn apply_one(&mut self, index: Tindex, op: EditOp) -> Result<(), EditError> {
        let ops = [op];
        self.apply_entries(&[(index, None, &ops)])
            .map_err(|error| match error {
                EditError::BulkTransaction { source, .. } => *source,
                other => other,
            })
    }

    /// Apply many transactions' edits as ONE edit: one reparse,
    /// one validation, all or nothing.
    ///
    /// Each entry names a transaction, the [`Fingerprint`] of the source text
    /// the caller was shown ([`transaction_fingerprint`](Self::transaction_fingerprint)),
    /// and the [`EditOp`]s to apply to it in order.
    ///
    /// 1. Every target is resolved and its fingerprint checked against the
    ///    current text before anything is rewritten.
    /// 2. Each transaction's new text is built from its old text, op by op.
    /// 3. Each file's rewrites are spliced into a copy of its rope
    ///    back-to-front, so no splice moves a span another one still needs.
    /// 4. The whole journal is re-parsed ONCE and checked: the count is
    ///    unchanged, every transaction outside the batch is byte-identical,
    ///    every edited one re-parsed in place and reads back as asked, and no
    ///    new imbalance appeared anywhere.
    ///
    /// Only then are the ropes and the journal replaced. Like every mutation
    /// here this is in memory; [`save`](Self::save) writes every touched file
    /// in one pass, refusing them all if any changed on disk.
    ///
    /// # Errors
    /// A failure that belongs to one entry — no such transaction, a stale
    /// fingerprint ([`EditError::ExternalChange`]), an op it cannot take, a
    /// read-back mismatch — is [`EditError::BulkTransaction`] with that entry's
    /// position in `edits`. A combined result that does not parse is
    /// [`EditError::ParseInvalidAfterEdit`]; a change outside the batch is
    /// [`EditError::Internal`]; a new imbalance is [`EditError::Unbalanced`].
    /// On any error `self` is unchanged.
    pub fn apply_batch(
        &mut self,
        edits: &[(Tindex, Fingerprint, Vec<EditOp>)],
    ) -> Result<(), EditError> {
        let entries: Vec<BatchEntry<'_>> = edits
            .iter()
            .map(|(index, fingerprint, ops)| (*index, Some(fingerprint), ops.as_slice()))
            .collect();
        self.apply_entries(&entries)
    }

    /// [`apply_batch`](Self::apply_batch)'s body, with the fingerprint optional
    /// so the single-op methods share every line of it.
    pub(crate) fn apply_entries(&mut self, entries: &[BatchEntry<'_>]) -> Result<(), EditError> {
        let mut ops = entries.iter().flat_map(|(_, _, ops)| ops.iter());
        let asserts = ops.any(|op| matches!(op, EditOp::SetAssertedQuantity { .. }));
        let done = self.apply_entries_with(entries, Figures::AsThere);
        if done.is_ok() || !asserts {
            return done;
        }
        // A figure's style is never why an edit fails.
        [Figures::AsNew, Figures::Marked('.'), Figures::Marked(',')]
            .into_iter()
            .find_map(|figures| self.apply_entries_with(entries, figures).ok())
            .map_or(done, Ok)
    }

    fn apply_entries_with(
        &mut self,
        entries: &[BatchEntry<'_>],
        figures: Figures,
    ) -> Result<(), EditError> {
        let attributed = |index: usize, source: EditError| EditError::BulkTransaction {
            index,
            source: Box::new(source),
        };

        // 1. Resolve every target to its position, once each.
        let mut positions: Vec<usize> = Vec::with_capacity(entries.len());
        let mut seen: HashSet<usize> = HashSet::with_capacity(entries.len());
        for (at, (index, _, _)) in entries.iter().enumerate() {
            let position = self
                .position_of(*index)
                .ok_or_else(|| attributed(at, EditError::TransactionNotFound(index.0)))?;
            if self
                .journal
                .is_from_csv(&self.journal.transactions[position])
            {
                let file = &self.journal.transactions[position].source_file;
                return Err(attributed(at, self.no_buffer(file)));
            }
            if !seen.insert(position) {
                return Err(attributed(
                    at,
                    EditError::Unsupported(format!(
                        "transaction #{} is listed more than once in the batch",
                        index.0
                    )),
                ));
            }
            positions.push(position);
        }

        // 2-3. Rewrite each transaction from its own text; splice per file.
        let mut by_file: HashMap<&Path, Vec<usize>> = HashMap::new();
        for (at, &position) in positions.iter().enumerate() {
            by_file
                .entry(self.journal.transactions[position].source_file.as_path())
                .or_default()
                .push(at);
        }
        let types = MoneyAccounts::of(&self.journal);
        let mut rewrites: Vec<Option<Rewrite>> = entries.iter().map(|_| None).collect();
        let mut candidates: HashMap<PathBuf, Rope> = HashMap::new();
        for (key, members) in by_file {
            let rope = self.rope_for(key)?;
            let lines = Lines::new(rope);
            let terminator = dominant_terminator(rope);
            let mut splices: Vec<(usize, usize, String)> = Vec::new();
            for at in members {
                let (_, fingerprint, ops) = entries[at];
                let txn = &self.journal.transactions[positions[at]];
                let (start, end) = txn_char_range(&lines, txn)?;
                let old = rope.slice(start..end).to_string();
                if let Some(expected) = fingerprint
                    && !expected.content_matches(&Fingerprint::of_bytes(old.as_bytes()))
                {
                    return Err(attributed(at, EditError::ExternalChange));
                }
                let settled;
                let ops = match ops.first() {
                    Some(EditOp::ReplaceWithLots(body)) => {
                        let body = crate::lot_writer::settle_lots(&self.journal, Some(txn), body)
                            .map_err(|error| {
                                attributed(at, EditError::Unsupported(error.to_string()))
                            })?
                            .into_owned();
                        settled = std::iter::once(EditOp::ReplaceWithLots(Box::new(body)))
                            .chain(ops.iter().skip(1).cloned())
                            .collect::<Vec<_>>();
                        settled.as_slice()
                    }
                    _ => ops,
                };
                let rewrite =
                    rewrite_transaction(&self.journal, txn, &old, ops, terminator, &types, figures)
                        .map_err(|error| attributed(at, error))?;
                if rewrite.text != old {
                    splices.push((start, end, rewrite.text.clone()));
                }
                rewrites[at] = Some(rewrite);
            }
            if splices.is_empty() {
                continue;
            }
            splices.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
            let mut candidate = rope.clone();
            for (start, end, text) in splices {
                candidate.remove(start..end);
                candidate.insert(start, &text);
            }
            candidates.insert(key.to_path_buf(), candidate);
        }
        // Every op asked for what the file already says.
        if candidates.is_empty() {
            return Ok(());
        }

        // 4. One reparse, one validation.
        let targets: HashMap<usize, (usize, &Rewrite)> = positions
            .iter()
            .zip(&rewrites)
            .enumerate()
            .filter_map(|(at, (&position, rewrite))| Some((position, (at, rewrite.as_ref()?))))
            .collect();
        let reparsed = self.validate_batch(&candidates, &targets)?;

        self.commit_all(candidates, reparsed)
    }

    /// The batch analogue of [`validate_with`](Self::validate_with): reparse
    /// ONCE with every `candidates` rope substituted, then prove the batch did
    /// exactly what it asked. `targets` maps an edited transaction's position
    /// to its entry and planned rewrite.
    ///
    /// A batch only rewrites transactions in place, so the before and after
    /// sequences line up position for position — no prefix/suffix alignment
    /// ([`check_single_change`]) is needed, and anything that does not line up
    /// is itself the failure.
    fn validate_batch(
        &self,
        candidates: &HashMap<PathBuf, Rope>,
        targets: &HashMap<usize, (usize, &Rewrite)>,
    ) -> Result<Journal, EditError> {
        let mut texts = self.rope_texts();
        let mut replaced = HashMap::new();
        for (key, candidate) in candidates {
            let path = self.vault_path_of(key)?;
            if let Some(old) = texts.insert(path.clone(), candidate.to_string()) {
                replaced.insert(path, old);
            }
        }
        let before = transaction_sources(&self.journal, &self.text_before(&texts, &replaced))?;
        let reparsed = self.reparse(&texts)?;
        if reparsed.transactions.len() != before.len() {
            return Err(EditError::Internal(format!(
                "expected {} transactions after the batch, found {}",
                before.len(),
                reparsed.transactions.len()
            )));
        }
        let after = transaction_sources(&reparsed, &self.text_of(&texts))?;

        for (position, (was, now)) in before.iter().zip(&after).enumerate() {
            match targets.get(&position) {
                Some(&(at, rewrite)) => {
                    let attributed = |source: EditError| EditError::BulkTransaction {
                        index: at,
                        source: Box::new(source),
                    };
                    if now.0 != was.0 || strip_terminator(now.1) != strip_terminator(&rewrite.text)
                    {
                        return Err(attributed(EditError::Internal(
                            "the edited transaction did not re-parse in place".to_string(),
                        )));
                    }
                    rewrite
                        .expected
                        .check(
                            &reparsed,
                            &self.journal.transactions[position],
                            &reparsed.transactions[position],
                        )
                        .map_err(attributed)?;
                }
                None => {
                    if now.0 != was.0 || strip_terminator(now.1) != strip_terminator(was.1) {
                        return Err(EditError::Internal(
                            "the batch changed a transaction outside it; only the listed \
                             transactions may change"
                                .to_string(),
                        ));
                    }
                }
            }
        }
        check_no_new_imbalance(&self.journal, &before, &reparsed, &after)?;
        check_no_new_strict_finding(&self.journal, &reparsed)?;
        Ok(reparsed)
    }

    /// The position in `journal.transactions` of the transaction with `index`.
    /// A `tindex` is its 1-based file-order position, so that is tried first;
    /// the scan is the backstop, never the common path.
    fn position_of(&self, index: Tindex) -> Option<usize> {
        let transactions = &self.journal.transactions;
        (index.0 as usize)
            .checked_sub(1)
            .filter(|&guess| transactions.get(guess).is_some_and(|t| t.index == index))
            .or_else(|| transactions.iter().position(|t| t.index == index))
    }

    /// Decide which file the new transaction lands in and where within that file's
    /// rope, plus the separating text. [`InsertPosition::Append`] (and an empty
    /// journal) append to the main file; [`InsertPosition::DateOrdered`] places the
    /// row next to its chronological neighbors ACROSS all files (see the enum docs).
    ///
    /// # Choosing between the two neighbors (DL-6)
    /// When the chronological predecessor and successor live in DIFFERENT files,
    /// this choice decides which `include` receives the row. Always following the
    /// predecessor was wrong: with `include 2025.journal` / `include
    /// 2026.journal`, a new `2026-01-05` whose predecessor is `2025-11-01` was
    /// written into **`2025.journal`**, breaking the per-year organisation and
    /// `hledger check ordereddates`.
    ///
    /// Always following the successor is equally wrong in the mirror case: a new
    /// `2025-12-15` between the same two neighbors belongs in `2025.journal`.
    /// Neither neighbor is inherently right, so the tiebreak is the one fact that
    /// distinguishes them — which neighbor's date shares a longer prefix with the
    /// new one. On ISO dates that reads directly as *same year, then same month,
    /// then same day*, which is what a per-year or per-month `include` layout
    /// encodes, and it needs no assumption about file NAMES. A tie keeps the
    /// predecessor, preserving the single-file behaviour.
    fn placement_for(
        &self,
        body: &str,
        txn: &Transaction,
        position: InsertPosition,
    ) -> Result<Placement, EditError> {
        if position == InsertPosition::Append || self.journal.transactions.is_empty() {
            return self.append_to_main(body);
        }
        // An entry made from CSV data is nobody's neighbour: nothing can be
        // written beside it.
        let written = || {
            self.journal
                .transactions
                .iter()
                .filter(|existing| !self.journal.is_from_csv(existing))
        };
        // PREDECESSOR: the latest existing transaction dated `<=` the new one. On a
        // date tie `max_by` yields the LAST such in file order, so the new row joins
        // the end of its same-date/period group.
        let predecessor = written()
            .filter(|existing| existing.date.as_str() <= txn.date.as_str())
            .max_by(|a, b| a.date.cmp(&b.date));
        // SUCCESSOR: the earliest existing transaction dated `>` the new one, the
        // FIRST such in file order on a date tie.
        let successor = written()
            .filter(|existing| existing.date.as_str() > txn.date.as_str())
            .min_by(|a, b| a.date.cmp(&b.date));
        if predecessor.is_none() && successor.is_none() {
            return self.append_to_main(body);
        }
        let placement =
            self.place_between(&txn.date, predecessor, successor, body, &mut HashMap::new())?;
        self.keep_in_folder(placement, body, &mut HashMap::new())
    }

    /// Where a transaction goes between its date neighbours (see
    /// [`placement_for`](Self::placement_for)), with each file's line index
    /// built at most once per `lines` cache.
    fn place_between<'s>(
        &'s self,
        date: &str,
        predecessor: Option<&Transaction>,
        successor: Option<&Transaction>,
        body: &str,
        lines: &mut HashMap<PathBuf, Lines<'s>>,
    ) -> Result<Placement, EditError> {
        for txn in [predecessor, successor].into_iter().flatten() {
            if !lines.contains_key(&txn.source_file) {
                let built = Lines::new(self.rope_for(&txn.source_file)?);
                lines.insert(txn.source_file.clone(), built);
            }
        }
        let lines_of = |file: &Path| {
            lines
                .get(file)
                .ok_or_else(|| EditError::Internal(format!("no line index for {}", file.display())))
        };
        let insert_after = |predecessor: &Transaction| {
            self.insert_after(predecessor, body, lines_of(&predecessor.source_file)?)
        };
        let insert_before = |successor: &Transaction| {
            self.insert_before(successor, body, lines_of(&successor.source_file)?)
        };
        match (predecessor, successor) {
            // Both neighbors in one file (the common single-file case), or no
            // successor at all: follow the predecessor.
            (Some(predecessor), None) => insert_after(predecessor),
            (Some(predecessor), Some(successor)) => {
                let successor_is_closer_in_period = predecessor.source_file
                    != successor.source_file
                    && shared_date_prefix(&successor.date, date)
                        > shared_date_prefix(&predecessor.date, date);
                if successor_is_closer_in_period {
                    insert_before(successor)
                } else {
                    insert_after(predecessor)
                }
            }
            // No predecessor ⇒ the new row precedes every existing one: place it
            // before the successor, which is then the earliest transaction.
            (None, Some(successor)) => insert_before(successor),
            (None, None) => Err(EditError::Internal(
                "a non-empty journal has neither a predecessor nor a successor".into(),
            )),
        }
    }

    /// Append `body` to the MAIN file with exactly one blank separator line.
    fn append_to_main(&self, body: &str) -> Result<Placement, EditError> {
        self.append_to(&self.main_key, body)
    }

    /// Append `body` to the buffered file `key` with exactly one blank
    /// separator line.
    fn append_to(&self, key: &Path, body: &str) -> Result<Placement, EditError> {
        let rope = self.rope_for(key)?;
        Ok(Placement {
            file_key: key.to_path_buf(),
            insertion: append_insertion(rope, body).with_terminator(dominant_terminator(rope)),
        })
    }

    /// Where [`add_transaction_to`](Self::add_transaction_to) puts `txn`:
    /// between its date neighbours among the transactions of file `key`
    /// only, or at that file's end when it holds none.
    fn placement_in_file(
        &self,
        key: &Path,
        body: &str,
        txn: &Transaction,
    ) -> Result<Placement, EditError> {
        let in_file = || {
            self.journal
                .transactions
                .iter()
                .filter(|existing| existing.source_file == key)
        };
        // Ties as in `placement_for`: the last predecessor and the first
        // successor in file order.
        let predecessor = in_file()
            .filter(|existing| existing.date.as_str() <= txn.date.as_str())
            .max_by(|a, b| a.date.cmp(&b.date));
        let successor = in_file()
            .filter(|existing| existing.date.as_str() > txn.date.as_str())
            .min_by(|a, b| a.date.cmp(&b.date));
        if predecessor.is_none() && successor.is_none() {
            return self.append_to(key, body);
        }
        self.place_between(&txn.date, predecessor, successor, body, &mut HashMap::new())
    }

    /// Insert `body` immediately after `predecessor`'s span, IN THE PREDECESSOR'S
    /// OWN file. When the predecessor is the last content in that file this uses the
    /// same end-of-file/trailing-newline handling as an append; otherwise it opens a
    /// fresh blank separator line and lets the existing blank below separate the new
    /// row from the next transaction.
    ///
    /// Since PARSE-7 a transaction's `source_span` already runs past its trailing
    /// indented comment lines, so anchoring on the span's end keeps a
    /// `; subscription: false` written under the last posting attached to the
    /// transaction it belongs to.
    fn insert_after(
        &self,
        predecessor: &Transaction,
        body: &str,
        lines: &Lines<'_>,
    ) -> Result<Placement, EditError> {
        let rope = self.rope_for(&predecessor.source_file)?;
        let (_, end) = txn_char_range(lines, predecessor)?;
        let insertion = if end >= rope.len_chars() {
            append_insertion(rope, body)
        } else {
            Insertion {
                offset: end,
                prefix: "\n".to_string(),
                body: body.to_string(),
            }
        };
        Ok(Placement {
            file_key: predecessor.source_file.clone(),
            insertion: insertion.with_terminator(lines.terminator()),
        })
    }

    /// Insert `body` immediately before `successor`'s header, IN THE SUCCESSOR's
    /// OWN file, with a trailing blank separator; whatever precedes the anchor
    /// (directives or a blank) stays above the new row.
    ///
    /// The anchor backs up over any comment block written directly above the
    /// header (DL-6): a `; note about this trip` line describes the transaction
    /// under it, and inserting between the two silently re-parents the note to
    /// the new row.
    fn insert_before(
        &self,
        successor: &Transaction,
        body: &str,
        lines: &Lines<'_>,
    ) -> Result<Placement, EditError> {
        let (start, _) = txn_char_range(lines, successor)?;
        let header_line0 = successor.source_span.0.line.saturating_sub(1) as usize;
        let anchor_line0 = carried_comment_start(successor);
        let offset = if anchor_line0 == header_line0 {
            start
        } else {
            lines.line_to_char(anchor_line0)?
        };
        Ok(Placement {
            file_key: successor.source_file.clone(),
            insertion: Insertion {
                offset,
                prefix: String::new(),
                body: format!("{body}\n"),
            }
            .with_terminator(lines.terminator()),
        })
    }

    /// Save every file whose rope changed since load back to disk, atomically,
    /// refusing (and writing NOTHING) if any changed file was modified externally.
    ///
    /// First every dirty file is re-read and its content hash compared to its
    /// load-time fingerprint. If ANY dirty file changed on disk this returns
    /// [`EditError::ExternalChange`] before writing anything. Otherwise each
    /// dirty file is written to a temp file in its own directory, `fsync`ed, and
    /// `rename`d over the target, and its fingerprint is refreshed and its dirty
    /// flag cleared. Unchanged files (including untouched includes) are never
    /// rewritten.
    ///
    /// # The remaining race, and why there is no lock
    /// The two passes are not atomic against another writer, so a write landing
    /// between a file's check and its rename is still lost. Each file is
    /// therefore re-checked immediately before it is written, which narrows the
    /// window from "every check plus every write" to the microseconds between
    /// one file's hash and its own rename.
    ///
    /// It is deliberately not closed with an `flock`/lockfile. An advisory lock
    /// binds only processes that take it, and the writers that actually race
    /// here — Emacs, vim, an editor's autosave, `rsync` — take none, so it would
    /// not prevent the loss. What it *would* add is a way for a crashed or
    /// suspended GUI holding a long-lived editor to wedge every CLI invocation
    /// against the user's own books. The content hash refuses to clobber and
    /// costs nothing; that is the better trade for an irreplaceable record.
    ///
    /// # Errors
    /// [`EditError::ExternalChange`] or [`EditError::Io`].
    pub fn save(&mut self) -> Result<(), EditError> {
        self.save_then(|| Ok(()))
    }

    /// [`save`](Self::save), and then `finish` — one more write that must land
    /// with the journal's (accrual's recognition file). When `finish` fails,
    /// every journal file this save wrote is put back exactly as when one of
    /// the journal's own files fails ([`write_pinned`]), and `finish`'s error
    /// is returned: the pair landed together or not at all. `finish` runs only
    /// once every journal file has landed, and not at all when one of them
    /// failed.
    ///
    /// # Errors
    /// As [`save`](Self::save), or `finish`'s error;
    /// [`EditError::PartiallySaved`] when putting a journal file back failed.
    pub fn save_then(
        &mut self,
        finish: impl FnOnce() -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        // A fixed order (the files are a hash map): a failure part-way is
        // then the same failure every time, and the roll-back walks it back.
        let mut dirty: Vec<PathBuf> = self
            .files
            .iter()
            .filter(|(_, file)| file.dirty)
            .map(|(key, _)| key.clone())
            .collect();
        dirty.sort();
        let writes = dirty
            .iter()
            .map(|key| {
                let file = self.files.get(key).ok_or_else(|| {
                    EditError::Internal(format!(
                        "no loaded buffer for source file {}",
                        key.display()
                    ))
                })?;
                Ok(PinnedWrite {
                    path: file.path.clone(),
                    text: file.rope.to_string(),
                    expected: file.revision.clone(),
                })
            })
            .collect::<Result<Vec<_>, EditError>>()?;
        let vault = Arc::clone(&self.vault);
        write_pinned_then(&*vault, &writes, finish, |at, revision, landed| {
            let path = &writes[at].path;
            if let Some((_, known)) = self.sources.iter_mut().find(|(p, _)| p == path) {
                *known = Some(revision.clone());
            }
            if let Some(file) = self.files.get_mut(&dirty[at]) {
                file.revision = revision;
                // A rolled-back file is on disk as it was loaded (under a new
                // revision), so the buffer's edit is still unsaved.
                file.dirty = landed == Landed::RolledBack;
                if landed == Landed::Written {
                    file.saved = file.rope.clone();
                }
            }
        })
    }
}

/// One file [`write_pinned`] writes: its new text, and the revision it must
/// still be.
pub(crate) struct PinnedWrite {
    /// Where.
    pub(crate) path: VaultPath,
    /// The whole new text.
    pub(crate) text: String,
    /// What the file must still be (what was read).
    pub(crate) expected: Revision,
}

/// [`write_pinned`] for a caller that planned its own texts outside an editor
/// (the accounts editor's bulk save): every `(path, text,
/// revision)` is checked against its revision before any is written, then each
/// is replaced over it.
///
/// # Errors
/// [`EditError::ExternalChange`] when any file changed since it was read
/// (nothing is written); [`EditError::Io`] for a failed write.
pub fn write_files_pinned(
    vault: &dyn Vault,
    writes: &[(VaultPath, String, Revision)],
) -> Result<(), EditError> {
    let writes: Vec<PinnedWrite> = writes
        .iter()
        .map(|(path, text, expected)| PinnedWrite {
            path: path.clone(),
            text: text.clone(),
            expected: expected.clone(),
        })
        .collect();
    write_pinned(vault, &writes, |_, _, _| {})
}

/// What became of one file [`write_pinned`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Landed {
    /// It holds the new text, at the reported revision.
    Written,
    /// It was written, then put back to the bytes it was read with after a
    /// later file failed: old text, at the reported (new) revision.
    RolledBack,
}

/// Write every file in `writes`, each only over the revision it was read at:
/// [`JournalEditor::save`]'s two passes, shared with the time files' editor
/// ([`crate::time::files::TimeFiles`]).
///
/// Pass 1 is the external-change guard for every file, writing nothing if any
/// changed. Pass 2 atomically replaces each file, the write itself re-checking
/// identity and content right up to the replacement ([`Vault::replace`]), so
/// the TOCTOU window is a single file's last look to its rename rather than
/// the whole pass.
///
/// # A failure part-way is rolled back
///
/// When file `k` fails, files `0..k` already hold the new text. Each is put
/// back to the bytes pass 1 read, **pinned to the revision this call just
/// wrote** — so an edit someone saved over it in the meantime is never
/// clobbered — and the original error is returned: nothing was written, which
/// is now true. Only if a roll-back itself fails is the answer
/// [`EditError::PartiallySaved`], naming the files left holding the new text.
///
/// `written` hears each file's final revision and whether it holds the new text
/// ([`Landed::Written`]) or its old one ([`Landed::RolledBack`]), so the caller
/// knows exactly which files are now which.
///
/// # Errors
/// [`EditError::ExternalChange`], [`EditError::Io`] or
/// [`EditError::PartiallySaved`].
pub(crate) fn write_pinned(
    vault: &dyn Vault,
    writes: &[PinnedWrite],
    written: impl FnMut(usize, Revision, Landed),
) -> Result<(), EditError> {
    write_pinned_then(vault, writes, || Ok(()), written)
}

/// [`write_pinned`], then `finish` once every file has landed: a failing
/// `finish` rolls the files back as a failing file would, so a write that
/// must land with these files (and can't be one of them: it may create its
/// file) lands with them or not at all.
fn write_pinned_then(
    vault: &dyn Vault,
    writes: &[PinnedWrite],
    finish: impl FnOnce() -> Result<(), EditError>,
    mut written: impl FnMut(usize, Revision, Landed),
) -> Result<(), EditError> {
    let mut originals = Vec::with_capacity(writes.len());
    for write in writes {
        match vault.read_pinned(&write.path, None) {
            Ok((bytes, current)) if write.expected.matches(&current) => originals.push(bytes),
            Ok(_) => return Err(EditError::ExternalChange),
            Err(error) if error.is_not_regular_file() => return Err(EditError::ExternalChange),
            Err(error) => return Err(storage_error(error)),
        }
    }
    let mut landed: Vec<Revision> = Vec::with_capacity(writes.len());
    let mut failure = None;
    for write in writes {
        match vault.replace(&write.path, write.text.as_bytes(), &write.expected) {
            Ok(revision) => landed.push(revision),
            Err(error) => {
                failure = Some(storage_error(error));
                break;
            }
        }
    }
    let failure = match failure {
        Some(error) => Some(error),
        None => finish().err(),
    };
    let Some(error) = failure else {
        for (at, revision) in landed.into_iter().enumerate() {
            written(at, revision, Landed::Written);
        }
        return Ok(());
    };
    let mut stuck = Vec::new();
    for (at, revision) in landed.into_iter().enumerate() {
        match vault.replace(&writes[at].path, &originals[at], &revision) {
            Ok(restored) => written(at, restored, Landed::RolledBack),
            Err(_) => {
                stuck.push(writes[at].path.to_string());
                written(at, revision, Landed::Written);
            }
        }
    }
    Err(if stuck.is_empty() {
        error
    } else {
        EditError::PartiallySaved {
            files: stuck,
            source: Box::new(error),
        }
    })
}

/// Whether the file at `path` differs in the vault from `revision`, its
/// load-time revision.
///
/// The file is **always** re-read and its content hashed (DL-3). An unchanged
/// mtime used to short-circuit this, which any mtime-preserving write defeats:
/// `cp -p`, `rsync -t`, `tar -x`, a snapshot or backup restore, an editor that
/// restores mtime, or simply two writes inside one tick on a coarse-granularity
/// filesystem (exFAT, SMB, older NFS). Reproduced with `touch -r`: an externally
/// added transaction was silently wiped by a `save()` that reported success.
///
/// Journals are small and a save is already dominated by a full reparse, so the
/// read costs nothing worth having a guess for.
///
/// Read without following a link, and judged on identity as well as content: a
/// name that became a symlink or a non-regular file, or now holds a different
/// inode than the one loaded, has changed whatever its bytes say.
pub(crate) fn file_changed_externally(
    vault: &dyn Vault,
    path: &VaultPath,
    revision: &Revision,
) -> Result<bool, EditError> {
    match vault.read_pinned(path, None) {
        Ok((_, current)) => Ok(!revision.matches(&current)),
        Err(error) if error.is_not_regular_file() => Ok(true),
        Err(error) => Err(storage_error(error)),
    }
}

// ---------------------------------------------------------------------------
// Line addressing (DL-1)
// ---------------------------------------------------------------------------

/// What the books hold for one [`CheckpointSpec`] by the end of its day.
struct CheckpointTally {
    /// The last transaction, in the order hledger reads them, that posts to the
    /// account by then.
    last: Option<usize>,
    /// The last one hledger counts on that very day.
    same_day: Option<usize>,
    balance: Dec,
}

impl CheckpointTally {
    fn of(journal: &Journal, specs: &[CheckpointSpec]) -> Result<Vec<Self>, DecError> {
        let mut tallies: Vec<Self> = specs
            .iter()
            .map(|_| Self {
                last: None,
                same_day: None,
                balance: Dec::zero(),
            })
            .collect();
        let mut exact: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut inclusive = Vec::new();
        for (at, spec) in specs.iter().enumerate() {
            if spec.inclusive {
                inclusive.push(at);
            } else {
                exact.entry(&spec.account.0).or_default().push(at);
            }
        }
        for (position, txn) in journal.transactions.iter().enumerate() {
            for posting in &txn.postings {
                let own = exact.get(posting.account.0.as_str());
                let parents = inclusive.iter().filter(|&&at| {
                    crate::reconcile::checkpoint::covers(
                        &specs[at].account.0,
                        true,
                        &posting.account.0,
                    )
                });
                for &at in own.into_iter().flatten().chain(parents) {
                    let (spec, tally) = (&specs[at], &mut tallies[at]);
                    let date = crate::assertions::effective_date(txn, posting);
                    if date > spec.date.as_str() {
                        continue;
                    }
                    tally.last = Some(position);
                    if date == spec.date {
                        tally.same_day = Some(position);
                    }
                    let moved =
                        crate::reconcile::checkpoint::quantity_in(posting, &spec.commodity)?;
                    tally.balance = tally.balance.add(moved)?;
                }
            }
        }
        Ok(tallies)
    }
}

/// Refuse unless `journal` holds an entry for each of `specs` whose balance
/// check passes, as hledger makes it, and whose statement figure is what the
/// tags add up to.
fn checkpoints_hold(journal: &Journal, specs: &[CheckpointSpec]) -> Result<(), EditError> {
    if specs.is_empty() {
        return Ok(());
    }
    let checkpoints = Checkpoints::find(journal);
    let totals = checkpoints.statement_totals(journal);
    let failures = crate::assertions::check_balance_assertions(journal)?;
    let mut refused = Vec::new();
    for spec in specs {
        let written = checkpoints
            .all()
            .iter()
            .zip(&totals)
            .rev()
            .find(|(checkpoint, _)| {
                checkpoint.account == spec.account
                    && checkpoint.commodity == spec.commodity
                    && checkpoint.date == spec.date
            });
        let holds = match written {
            Some((checkpoint, total)) => {
                !failures.iter().any(|failure| {
                    failure.transaction_index == checkpoint.position
                        && failure.account == checkpoint.account
                }) && *total == Some(spec.statement)
            }
            None => false,
        };
        if !holds {
            refused.push(spec.account.0.clone());
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(EditError::CheckpointRefused { accounts: refused })
    }
}

/// Transactions by `(date, file order)`, for finding a new transaction's date
/// neighbours by binary search: the same answer as [`JournalEditor::placement_for`]'s
/// two scans (the latest-dated `<=`, last in file order on a tie; the
/// earliest-dated `>`, first in file order on a tie). Entries made from CSV
/// data are left out, as there.
struct DateOrder(Vec<usize>);

impl DateOrder {
    fn of(journal: &Journal) -> Self {
        let transactions = &journal.transactions;
        let mut order: Vec<usize> = (0..transactions.len())
            .filter(|&at| !journal.is_from_csv(&transactions[at]))
            .collect();
        order.sort_by(|&a, &b| {
            transactions[a]
                .date
                .cmp(&transactions[b].date)
                .then(a.cmp(&b))
        });
        Self(order)
    }

    fn neighbors<'t>(
        &self,
        transactions: &'t [Transaction],
        date: &str,
    ) -> (Option<&'t Transaction>, Option<&'t Transaction>) {
        let split = self
            .0
            .partition_point(|&at| transactions[at].date.as_str() <= date);
        (
            split.checked_sub(1).map(|at| &transactions[self.0[at]]),
            self.0.get(split).map(|&at| &transactions[at]),
        )
    }
}

/// An **LF-only** line index over a rope: the char offset at which each line
/// starts, where a line ends at `\n` and at nothing else.
///
/// # Why not ropey's own line index
/// The parser numbers lines with [`str::lines`], which ends a line at `\n` only
/// (a paired `\r` is stripped from the line's *content*, not counted as a second
/// break). Ropey follows Unicode instead and **additionally** treats `U+000B`
/// VT, `U+000C` FF, a lone `U+000D` CR, `U+0085` NEL, `U+2028` LS and `U+2029`
/// PS as line breaks. One such character anywhere in a file therefore pushed
/// every `source_span.line` below it out of step with the buffer, and every edit
/// addressed the wrong lines: deleting a transaction destroyed a *posting
/// belonging to a different transaction* and left a journal hledger refuses to
/// load, with no error from the write path (DL-1).
///
/// The triggers are ordinary, not exotic — `U+000C` is the standard Emacs/ledger
/// `^L` page separator, and a lone `\r` is routine CSV-import residue.
///
/// # Why this shape of fix
/// Line numbers stay the addressing scheme; only their *interpretation* moves,
/// from ropey's definition to the parser's. The alternatives were worse:
/// recording byte offsets in `source_span` would change a field the wire layer
/// publishes as hledger's `tsourcepos` and force a model change through five
/// files outside this module, and refusing to open a file containing a non-LF
/// break would make a journal hledger reads perfectly un-openable. Character
/// offsets — all that [`Rope::insert`]/[`Rope::remove`] consume — mean the same
/// thing under either definition, so nothing but the line↔char mapping had to
/// change.
struct Lines<'a> {
    rope: &'a Rope,
    /// The file's [`dominant_terminator`], found on first use and then kept,
    /// so a batch reusing one index doesn't rescan the file per insertion.
    terminator: std::cell::OnceCell<&'static str>,
    /// Char offset of the start of each line: always begins with `0` and gains
    /// an entry after every `\n`. A text ending in `\n` therefore has a final
    /// empty line, matching both ropey's `len_lines` convention (so
    /// one-past-the-end addressing keeps working) and `str::lines` numbering.
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(rope: &'a Rope) -> Self {
        let mut starts = vec![0usize];
        let mut offset = 0usize;
        for chunk in rope.chunks() {
            for ch in chunk.chars() {
                offset += 1;
                if ch == '\n' {
                    starts.push(offset);
                }
            }
        }
        Self {
            rope,
            starts,
            terminator: std::cell::OnceCell::new(),
        }
    }

    /// The file's [`dominant_terminator`].
    fn terminator(&self) -> &'static str {
        self.terminator
            .get_or_init(|| dominant_terminator(self.rope))
    }

    /// The number of lines, on ropey's convention (a trailing `\n` yields a
    /// final empty line; the empty buffer has one line).
    fn len(&self) -> usize {
        self.starts.len()
    }

    /// The char offset at which 0-based `line0` starts. `line0 == len()` is
    /// accepted and yields end-of-buffer, so a transaction that ends at EOF
    /// needs no special case.
    fn line_to_char(&self, line0: usize) -> Result<usize, EditError> {
        match self.starts.get(line0) {
            Some(&start) => Ok(start),
            None if line0 == self.starts.len() => Ok(self.rope.len_chars()),
            None => Err(EditError::Internal(format!(
                "line {line0} is out of range ({} lines)",
                self.starts.len()
            ))),
        }
    }

    /// The 0-based line containing char offset `char_idx`.
    fn char_to_line(&self, char_idx: usize) -> Result<usize, EditError> {
        if char_idx > self.rope.len_chars() {
            return Err(EditError::Internal(format!(
                "char {char_idx} is past the end of the buffer"
            )));
        }
        // `starts[0] == 0 <= char_idx` always holds, so this cannot underflow.
        Ok(self.starts.partition_point(|&start| start <= char_idx) - 1)
    }

    /// The text of 0-based `line0` including its terminator, or `None` past the
    /// end of the buffer.
    fn text(&self, line0: usize) -> Option<String> {
        let start = *self.starts.get(line0)?;
        let end = self
            .starts
            .get(line0 + 1)
            .copied()
            .unwrap_or_else(|| self.rope.len_chars());
        Some(self.rope.slice(start..end).to_string())
    }

    /// Whether `line0` exists and is a real blank line (has content — a newline
    /// and/or whitespace — but trims to empty). The phantom empty line after a
    /// trailing newline (zero chars) is not counted.
    fn is_blank(&self, line0: usize) -> bool {
        self.text(line0)
            .is_some_and(|text| !text.is_empty() && text.trim().is_empty())
    }

    /// Whether `line0` exists, is indented (starts with a space/tab), and is
    /// non-blank — i.e. a trailing in-transaction line (a posting-block comment)
    /// that belongs to the preceding transaction.
    fn is_indented_content(&self, line0: usize) -> bool {
        self.text(line0)
            .is_some_and(|text| text.starts_with([' ', '\t']) && !text.trim().is_empty())
    }

    /// Whether `line0` is a posting line: indented, non-blank, and not a `;`
    /// comment line (mirrors the parser, which treats every indented non-`;`
    /// line in a transaction body as a posting).
    fn is_posting(&self, line0: usize) -> bool {
        self.text(line0).is_some_and(|text| {
            let trimmed = text.trim_start();
            text.starts_with([' ', '\t']) && !trimmed.is_empty() && !trimmed.starts_with(';')
        })
    }

    /// The char range `[start, content_end)` of line `line0`'s content,
    /// excluding its trailing line terminator (`\r\n`/`\n`, or none at EOF).
    /// Used to rewrite a line's text while preserving its exact terminator.
    fn content_range(&self, line0: usize) -> Result<(usize, usize), EditError> {
        let start = self.line_to_char(line0)?;
        let text = self
            .text(line0)
            .ok_or_else(|| EditError::Internal(format!("line {line0} is out of range")))?;
        Ok((start, start + strip_terminator(&text).chars().count()))
    }
}

/// `text` without its final line terminator: one `\n`, and the `\r` of a `\r\n`
/// pair. Exactly what `str::lines` removes, so a line's content here is the
/// content the parser saw.
fn strip_terminator(text: &str) -> &str {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\r').unwrap_or(text)
}

/// The lines that go with `txn`, first and end, 0-based: the comment block above
/// it, and one blank line after it, if there is one.
fn deleted_lines(lines: &Lines, txn: &Transaction) -> (usize, usize) {
    let count = lines.len();
    // The parser carries trailing indented comment lines inside `source_span`;
    // looking for more is a backstop.
    let end = (txn.source_span.1.line.saturating_sub(1) as usize).min(count);
    let end = (end..count)
        .find(|&line| !lines.is_indented_content(line))
        .unwrap_or(count);
    let blank = end < count && lines.is_blank(end);
    (
        carried_comment_start(txn).min(count),
        end + usize::from(blank),
    )
}

/// The half-open rope char range `[start, end)` covering a transaction's
/// `source_span` — the header line through the line after its last body line.
/// [`Lines::line_to_char`] accepts a one-past-the-end line index, so a final
/// transaction that ends at EOF is handled without special-casing.
fn txn_char_range(lines: &Lines, txn: &Transaction) -> Result<(usize, usize), EditError> {
    let len_lines = lines.len();
    let start_line0 = txn.source_span.0.line.saturating_sub(1) as usize;
    let end_line0 = txn.source_span.1.line.saturating_sub(1) as usize;
    let start = lines.line_to_char(start_line0.min(len_lines))?;
    let end = lines.line_to_char(end_line0.min(len_lines))?;
    Ok((start, end))
}

/// The 0-based line of the `posting_index`-th posting of the transaction whose
/// header is on line `header_line0`, scanning posting lines in the half-open line
/// range `(header_line0, scan_end0)`. Blank and `;` comment lines are skipped, so
/// postings map to source lines by ordinal position.
fn nth_posting_line(
    lines: &Lines,
    header_line0: usize,
    scan_end0: usize,
    posting_index: usize,
) -> Option<usize> {
    let end = scan_end0.min(lines.len());
    (header_line0 + 1..end)
        .filter(|line0| lines.is_posting(*line0))
        .nth(posting_index)
}

/// The rope char range `[start, end)` of the account token on posting line
/// `line0`, matched as the first occurrence of `current_account` after the line's
/// indentation and any `*`/`!` status marker (skipping a leading `(`/`[` virtual
/// bracket). Only the account name is spanned, so replacing it leaves the marker,
/// amount, assertion, comment, and whitespace untouched.
fn locate_account_token(
    lines: &Lines,
    line0: usize,
    current_account: &str,
) -> Result<(usize, usize), EditError> {
    let text = lines
        .text(line0)
        .ok_or_else(|| EditError::Internal(format!("posting line {line0} is out of range")))?;
    let content = strip_terminator(&text);

    let indent_end = content
        .find(|c: char| c != ' ' && c != '\t')
        .unwrap_or(content.len());
    let after_indent = &content[indent_end..];
    let field_start = if after_indent.starts_with(['*', '!']) {
        let marker_end = indent_end + 1;
        let rest = &content[marker_end..];
        marker_end + (rest.len() - rest.trim_start_matches([' ', '\t']).len())
    } else {
        indent_end
    };

    let region = content.get(field_start..).unwrap_or("");
    let rel = region.find(current_account).ok_or_else(|| {
        EditError::Internal(format!(
            "account '{current_account}' not found on posting line {}",
            line0 + 1
        ))
    })?;
    let byte_start = field_start + rel;
    let byte_end = byte_start + current_account.len();
    let start_chars = content[..byte_start].chars().count();
    let end_chars = content[..byte_end].chars().count();
    let line_start = lines.line_to_char(line0)?;
    Ok((line_start + start_chars, line_start + end_chars))
}

fn count_trailing_newlines(rope: &Rope) -> usize {
    let len = rope.len_chars();
    let mut count = 0;
    while count < len && rope.get_char(len - 1 - count) == Some('\n') {
        count += 1;
    }
    count
}

// ---------------------------------------------------------------------------
// Elided amounts
// ---------------------------------------------------------------------------

/// `txn` with the amount cleared on any posting the ORIGINAL transaction
/// elided (`elided`, by written-posting position), so a re-render writes the
/// leg back blank instead of freezing the parser's inferred value into the
/// file. See [`JournalEditor::with_elisions_restored`] for why it is safe.
///
/// # When it declines
/// Nothing is cleared unless the posting count is unchanged (otherwise index `i`
/// no longer names the same leg), the group has no elided posting already, and
/// exactly one posting in the group was elided before. Any ambiguity leaves the
/// amounts explicit — the status quo, never a guess.
fn restore_elisions<'a>(txn: &'a Transaction, elided: &[bool]) -> Cow<'a, Transaction> {
    if elided.len() != txn.postings.len() {
        return Cow::Borrowed(txn);
    }
    let targets: Vec<usize> = [PostingType::Regular, PostingType::BalancedVirtual]
        .into_iter()
        .filter_map(|ptype| {
            let group = || {
                txn.postings
                    .iter()
                    .enumerate()
                    .filter(move |(_, p)| p.ptype == ptype)
            };
            if group().any(|(_, p)| p.amounts.is_empty()) {
                return None;
            }
            let mut was_elided = group().filter(|(i, _)| elided[*i]).map(|(i, _)| i);
            match (was_elided.next(), was_elided.next()) {
                (Some(only), None) => Some(only),
                _ => None,
            }
        })
        .collect();
    if targets.is_empty() {
        return Cow::Borrowed(txn);
    }
    let mut restored = txn.clone();
    for index in targets {
        restored.postings[index].amounts.clear();
    }
    Cow::Owned(restored)
}

/// How many leading characters two ISO dates share — 10 for the same day, 7 for
/// the same month, 4 for the same year, 0 for different millennia.
///
/// Both dates are normalized `YYYY-MM-DD` ASCII by the time they reach here, so
/// byte comparison is character comparison.
fn shared_date_prefix(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

/// The first line (0-based) of the comment block that belongs to `txn` and
/// travels with it — on a delete, and when a date-ordered insert must go above
/// it rather than between the note and what it describes (DL-6) — or its
/// header line when there is none.
///
/// The block is the transaction's [`Transaction::preceding_comment`]: the
/// comment lines directly above the header with no blank line between, which
/// hledger 2 reads as part of the transaction. Two parts of it
/// stay where they are, deliberately:
///
/// - **An org heading** (`* Section`) and everything above it. A heading
///   structures the file; it sits over every transaction below it, not just
///   the first, so deleting or displacing it with one would be the worse
///   rewrite.
/// - **A file's preamble**: a block that runs unbroken from the first line of
///   the file is the file's own header (`; My journal`, which also titles the
///   book), not a note about whichever transaction happens to come first.
///
/// Read from the model rather than rescanned, so a `;` line indented under the
/// previous transaction's last posting — which belongs to that posting — can
/// never be mistaken for part of this block.
fn carried_comment_start(txn: &Transaction) -> usize {
    let header_line0 = txn.source_span.0.line.saturating_sub(1) as usize;
    let carried = txn
        .preceding_comment
        .lines()
        .rev()
        .take_while(|line| !line.trim_start().starts_with('*'))
        .count();
    match header_line0.checked_sub(carried) {
        Some(start) if start > 0 => start,
        _ => header_line0,
    }
}

/// The line terminator to write into `rope`: `\r\n` when CRLF lines outnumber
/// bare-LF ones, else `\n`.
///
/// Inserting an LF-only transaction into a CRLF journal left a mixed-terminator
/// file, which the next whitespace-normalising tool rewrites wholesale — turning
/// a one-transaction edit into a whole-file diff (DL-6).
fn dominant_terminator(rope: &Rope) -> &'static str {
    // Bytes, not chars: `\r` and `\n` never occur inside a multi-byte UTF-8
    // sequence, so the counts are the same, at a fraction of the cost on a
    // large file. The `\r` state carries across chunk boundaries as before.
    terminator_of(rope.chunks().flat_map(str::bytes))
}

/// [`dominant_terminator`] for a file held as bytes rather than a rope: what a
/// caller appending to a journal outside the editor (an import, which writes
/// `before + appended`) uses so a CRLF journal gets CRLF appends.
#[must_use]
pub fn dominant_line_terminator(bytes: &[u8]) -> &'static str {
    terminator_of(bytes.iter().copied())
}

fn terminator_of(bytes: impl Iterator<Item = u8>) -> &'static str {
    let (crlf, lf, _) = bytes.fold(
        (0usize, 0usize, false),
        |(crlf, lf, prev_cr), byte| match byte {
            b'\n' if prev_cr => (crlf + 1, lf, false),
            b'\n' => (crlf, lf + 1, false),
            _ => (crlf, lf, byte == b'\r'),
        },
    );
    if crlf > lf { "\r\n" } else { "\n" }
}

/// [`dominant_terminator`] as first written, over chars: its oracle.
#[cfg(test)]
fn dominant_terminator_by_chars(rope: &Rope) -> &'static str {
    let (crlf, lf, _) = rope.chunks().flat_map(str::chars).fold(
        (0usize, 0usize, false),
        |(crlf, lf, prev_cr), ch| match ch {
            '\n' if prev_cr => (crlf + 1, lf, false),
            '\n' => (crlf, lf + 1, false),
            _ => (crlf, lf, ch == '\r'),
        },
    );
    if crlf > lf { "\r\n" } else { "\n" }
}

/// `text` with every `\n` rewritten to `terminator`. The formatter emits `\n`,
/// so this is a no-op for an LF file. `text` must be LF-only: a `\r\n` in it
/// would become `\r\r\n`.
#[must_use]
pub fn with_line_terminator(text: &str, terminator: &str) -> String {
    if terminator == "\n" {
        text.to_string()
    } else {
        text.replace('\n', terminator)
    }
}

/// The pieces of a rope insertion: insert `prefix` then `body` at `offset`.
struct Insertion {
    offset: usize,
    prefix: String,
    body: String,
}

impl Insertion {
    /// This insertion with its line terminators rewritten to `terminator`, so a
    /// CRLF journal keeps CRLF endings throughout.
    fn with_terminator(self, terminator: &str) -> Self {
        Self {
            offset: self.offset,
            prefix: with_line_terminator(&self.prefix, terminator),
            body: with_line_terminator(&self.body, terminator),
        }
    }
}

/// A resolved add placement: which file's rope to edit, and the [`Insertion`]
/// within it. Lets [`JournalEditor::add_transaction`] write a date-ordered row
/// into the `include`d file that holds its neighbors, not just the main file.
struct Placement {
    file_key: PathBuf,
    insertion: Insertion,
}

/// One (file, offset) gap's COMBINED insertion for
/// [`JournalEditor::add_transactions`] (the bulk path): several new
/// transactions that all resolved to the same anchor, landing in one splice
/// instead of N. See [`JournalEditor::build_bulk_groups`] for how `text` is
/// built and why it reads identically to N sequential single inserts.
struct BulkGroup {
    /// The char offset in the file's ORIGINAL (pre-batch) rope this group
    /// splices in at.
    offset: usize,
    /// `prefix` + every member's formatted body, chained together, ready to
    /// `Rope::insert` at `offset` as one splice.
    text: String,
    /// `text.chars().count()` — how far this splice shifts everything after
    /// `offset`, needed to compute another (lower-offset) group's members'
    /// FINAL position once both are applied.
    len: usize,
    /// This group's members, in date-ascending (chained) order: `(batch
    /// index into the `transactions` slice, that transaction's header's char
    /// offset WITHIN `text`, i.e. relative to `offset`)`.
    members: Vec<(usize, usize)>,
}

/// Every touched file's candidate rope, keyed by resolved absolute path —
/// [`JournalEditor::apply_bulk_groups`]'s first result, adopted into
/// `self.files` on a successful [`JournalEditor::add_transactions`].
type BulkCandidates = HashMap<PathBuf, Rope>;

/// One entry per input transaction (same order as the `transactions` slice
/// [`JournalEditor::add_transactions`] was called with): the file it landed
/// in and its header's char offset in that file's [`BulkCandidates`] rope.
type BulkPositions = Vec<(PathBuf, usize)>;

/// The [`Insertion`] that appends `body` at the end of `rope` with exactly one
/// blank separator line, matching whatever trailing-newline shape is already
/// present (no newline ⇒ close the last line and add a blank; one ⇒ add a blank;
/// already blank-terminated ⇒ none).
fn append_insertion(rope: &Rope, body: &str) -> Insertion {
    let len = rope.len_chars();
    let prefix = if len == 0 {
        String::new()
    } else {
        match count_trailing_newlines(rope) {
            0 => "\n\n".to_string(),
            1 => "\n".to_string(),
            _ => String::new(),
        }
    };
    Insertion {
        offset: len,
        prefix,
        body: body.to_string(),
    }
}

/// Find the transaction that was just inserted/replaced in the file keyed by
/// `file_key`, by the char offset of its header within that file's candidate
/// rope. Filtering on `file_key` disambiguates transactions that share a
/// `source_span` line number across different files.
fn locate_in_file<'a>(
    candidate: &Rope,
    reparsed: &'a Journal,
    file_key: &Path,
    header_char: usize,
) -> Result<&'a Transaction, EditError> {
    let line0 = Lines::new(candidate).char_to_line(header_char)?;
    let line1 =
        u32::try_from(line0 + 1).map_err(|_| EditError::Internal("line index overflow".into()))?;
    reparsed
        .transactions
        .iter()
        .find(|t| t.source_file == file_key && t.source_span.0.line == line1)
        .ok_or_else(|| EditError::Internal("could not locate the added transaction".into()))
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

/// Format a [`Transaction`] as clean, valid hledger journal text ending in a
/// newline.
///
/// The header is `DATE[=DATE2] [*|!] [(CODE)] [DESCRIPTION] [ ; COMMENT]`; each
/// posting is `    ACCOUNT<pad>AMOUNT`, with a 4-space indent, amounts aligned
/// with at least a 2-space account/amount gap. Amounts render via the amount's
/// own style: `$1234.56` for a left symbol, `1234.56 EUR` for a right one, using
/// the style's decimal mark (so a comma-decimal commodity round-trips), and
/// append `@`/`@@` costs. Digit-group separators are omitted (the plain form
/// always re-parses to the same value). A posting with an empty `amounts` vec is
/// rendered account-only (an elided/inferred posting). Each posting's `comment`
/// is emitted as a trailing `  ; comment` (like the header comment), so a
/// full-replace edit ([`JournalEditor::replace_transaction`]) preserves comments.
///
/// # Example
/// ```
/// use ledgeline_core::edit::format_transaction;
/// use ledgeline_core::model::*;
/// use ledgeline_core::decimal::Dec;
///
/// let dollars = AmountStyle {
///     side: CommoditySide::Left,
///     spaced: false,
///     decimal_mark: Some('.'),
///     digit_groups: None,
///     precision: 2,
/// };
/// let amount = Amount {
///     commodity: Commodity("$".into()),
///     quantity: Dec::new(180_000, 2),
///     style: dollars,
///     cost: None,
///     lot: None,
///     commodity_as_written: None,
/// };
/// let posting = |account: &str, amt: Option<Amount>| Posting {
///     status: Status::Unmarked,
///     ptype: PostingType::Regular,
///     account: AccountName(account.into()),
///     account_as_written: None,
///     amounts: amt.into_iter().collect(),
///     balance_assertion: None,
///     date: None,
///     date2: None,
///     comment: String::new(),
///     tags: vec![],
///     generated: None,
///     elided: false,
///     lot: None,
///     lot_marks: LotMarks::default(),
/// };
/// let txn = Transaction {
///     index: Tindex(1),
///     date: "2026-07-01".into(),
///     date2: None,
///     status: Status::Cleared,
///     code: String::new(),
///     description: "Landlord | rent".into(),
///     comment: String::new(),
///     preceding_comment: String::new(),
///     tags: vec![],
///     postings: vec![
///         posting("expenses:housing:rent", Some(amount)),
///         posting("assets:bank:checking", None),
///     ],
///     account_prefix: None,
///     source_span: (SourcePos { line: 1, column: 1 }, SourcePos { line: 3, column: 1 }),
///     source_file: std::path::PathBuf::new(),
/// };
/// assert_eq!(
///     format_transaction(&txn),
///     "2026-07-01 * Landlord | rent\n    \
///      expenses:housing:rent  $1800.00\n    assets:bank:checking\n"
/// );
/// ```
#[must_use]
pub fn format_transaction(txn: &Transaction) -> String {
    format_transaction_keeping(txn, &[], Digits::Plain)
}

/// [`format_transaction`], writing each amount's digit groups
/// ([`AmountStyle::digit_groups`]) the way `hledger print` does: `$4,200.00`,
/// `4 200,00 EUR`. A whole number that gains a group mark ends in its decimal
/// mark (`$1,234.`), as hledger writes it, so it can't be read as a decimal.
/// An import writes this way, in the style of the journal it appends to.
#[must_use]
pub fn format_transaction_grouped(txn: &Transaction) -> String {
    format_transaction_keeping(txn, &[], Digits::Grouped)
}

/// Whether a writer puts digit groups in the numbers it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Digits {
    /// No group marks: the editor's form, always read back as the same number.
    Plain,
    /// The style's group marks, as hledger writes them.
    Grouped,
}

/// [`format_transaction`], except that posting `i` is written as `kept[i]`'s
/// lines, verbatim, where that is `Some` ([`render_replacement`]).
fn format_transaction_keeping(
    txn: &Transaction,
    kept: &[Option<Vec<String>>],
    digits: Digits,
) -> String {
    let mut out = format_header(txn);
    out.push('\n');
    let amount_col = txn
        .postings
        .iter()
        .filter(|p| !p.amounts.is_empty())
        .map(|p| account_field(p).chars().count())
        .max()
        .unwrap_or(0);
    push_continuation_lines(&mut out, &txn.comment);
    for (at, posting) in txn.postings.iter().enumerate() {
        if let Some(lines) = kept.get(at).and_then(Option::as_ref) {
            for line in lines {
                out.push_str(line);
                out.push('\n');
            }
            continue;
        }
        for line in format_posting_lines(posting, amount_col, digits) {
            out.push_str(&line);
            out.push('\n');
        }
        push_continuation_lines(&mut out, &posting.comment);
    }
    out
}

/// `body`, re-rendered to replace `existing`, whose source text is `old` — but
/// every posting that reads exactly as it did keeps its original lines, byte
/// for byte (the `;` lines under it included).
///
/// The model keeps what hledger keeps, not how it was typed, so a full
/// re-render can only write a posting back in its canonical spelling. For a
/// posting nobody changed that is pure loss: an amount expression
/// (`($92.00 + $15.00) / 3`) would be frozen into its result, digit groups
/// (`1_000.00 EUR`) dropped, a Ledger lot reordered, a hand-aligned column
/// re-aligned. Keeping the line keeps all of it. A posting that did change is
/// rendered — writing its new value is the edit.
///
/// Postings pair up by position, so nothing is kept when the count changed.
///
/// The rendered postings are spelled as the entry's lines spell them
/// ([`Spelling`]): inside `apply account PREFIX` without the prefix, and with
/// the account and commodity aliases an unchanged account or amount was
/// written with, so they read back as they are.
///
/// # Errors
/// [`EditError::Unsupported`] for an account outside the `apply account`
/// scope the transaction is written in.
fn render_replacement(
    existing: &Transaction,
    old: &str,
    body: &Transaction,
) -> Result<String, EditError> {
    let written = written_postings(existing);
    let spelled = Spelling::of(existing).transaction(body, &written)?;
    if written.len() != body.postings.len() {
        return Ok(format_transaction(&spelled));
    }
    let lines = span_lines(old);
    let kept: Vec<Option<Vec<String>>> = written
        .iter()
        .zip(&body.postings)
        .enumerate()
        .map(|(at, (was, now))| {
            if !same_posting(was, now) {
                return None;
            }
            let first = posting_line_at(&lines, at).ok()?;
            let last = (first + 1..lines.len())
                .take_while(|&line| is_comment_content(&lines[line].content))
                .last()
                .unwrap_or(first);
            Some(
                lines[first..=last]
                    .iter()
                    .map(|line| line.content.clone())
                    .collect(),
            )
        })
        .collect();
    Ok(format_transaction_keeping(&spelled, &kept, Digits::Plain))
}

/// How the lines of one transaction spell what the model names.
///
/// The model keeps the names hledger reports: an account after the account
/// aliases in force and the `apply account` parent, an amount in its
/// canonical commodity. A line writes neither. Inside `apply account home` it
/// writes `food` for `home:food`; under `alias checking = assets:bank:checking`
/// it writes `checking`; under `commodity USD ; alias: $` it writes `$5` for
/// `USD 5`. The parser records both facts ([`Transaction::account_prefix`],
/// [`Posting::account_as_written`], [`Amount::commodity_as_written`]), and a
/// re-render writes them back:
///
/// - An account the entry already holds is written the way one of its lines
///   writes it — the paired posting's first, then any other. Every line of
///   one entry reads under the same aliases and parent, so that spelling reads
///   back as the same account. A posting moved to another account writes the
///   new name as given, without the parent; an alias that would rewrite it is
///   the round-trip guard's to refuse.
/// - An amount's commodity is spelled as the same part (amount, cost, lot
///   cost or assertion) of the paired posting spelled it, when that is the
///   same commodity; otherwise canonically. Unlike an account, a canonical
///   commodity always reads back as itself, so there is nothing to borrow
///   from the entry's other lines.
struct Spelling<'a> {
    /// The `apply account` parent in force ([`Transaction::account_prefix`]).
    prefix: Option<&'a str>,
    /// The entry's written postings, as parsed.
    was: Vec<&'a Posting>,
}

impl<'a> Spelling<'a> {
    fn of(txn: &'a Transaction) -> Self {
        Self {
            prefix: txn.account_prefix.as_deref(),
            was: written_postings(txn),
        }
    }

    /// `postings` as their lines write them, each paired with the parsed
    /// posting it replaces (`paired[i]`, when there is one).
    ///
    /// # Errors
    /// As [`Self::account`].
    fn postings(
        &self,
        postings: &[Posting],
        paired: &[&Posting],
    ) -> Result<Vec<Posting>, EditError> {
        postings
            .iter()
            .enumerate()
            .map(|(at, posting)| self.posting(posting, paired.get(at).copied()))
            .collect()
    }

    /// `txn` with its postings as its lines write them ([`Self::postings`]).
    ///
    /// # Errors
    /// As [`Self::account`].
    fn transaction(
        &self,
        txn: &Transaction,
        paired: &[&Posting],
    ) -> Result<Transaction, EditError> {
        Ok(Transaction {
            postings: self.postings(&txn.postings, paired)?,
            ..txn.clone()
        })
    }

    fn posting(&self, posting: &Posting, paired: Option<&Posting>) -> Result<Posting, EditError> {
        let paired_slots = paired.map(amount_slots);
        let spell = |slot: usize, amount: &Amount| {
            Self::amount(amount, paired_slots.as_ref().and_then(|slots| slots[slot]))
        };
        let amounts = match posting.amounts.as_slice() {
            [amount] => {
                let mut spelled = spell(0, amount);
                if let Some(cost) = spelled.cost.as_deref_mut() {
                    cost.amount = spell(1, &cost.amount);
                }
                if let Some(lot_cost) = spelled.lot.as_deref_mut().and_then(|lot| lot.cost.as_mut())
                {
                    lot_cost.amount = spell(2, &lot_cost.amount);
                }
                vec![spelled]
            }
            more => more.to_vec(),
        };
        let balance_assertion =
            posting
                .balance_assertion
                .as_ref()
                .map(|assertion| BalanceAssertion {
                    amount: spell(3, &assertion.amount),
                    ..assertion.clone()
                });
        Ok(Posting {
            account: AccountName(self.account(&posting.account.0, paired)?),
            account_as_written: None,
            amounts,
            balance_assertion,
            ..posting.clone()
        })
    }

    /// `account` as a line of this entry writes it.
    ///
    /// # Errors
    /// [`EditError::Unsupported`] for an account the entry doesn't hold that
    /// is not under its `apply account` parent: no line in the block can name
    /// it.
    fn account(&self, account: &str, paired: Option<&Posting>) -> Result<String, EditError> {
        let spelled = paired
            .into_iter()
            .chain(self.was.iter().copied())
            .find(|was| was.account.0 == account)
            .map(|was| {
                was.account_as_written
                    .clone()
                    .unwrap_or_else(|| was.account.0.clone())
            });
        match spelled {
            Some(spelled) => Ok(spelled),
            None => unscoped_account(account, self.prefix).map(str::to_string),
        }
    }

    /// `amount` (its own commodity only) spelled as `paired`, the same part of
    /// the posting it replaces, spelled that commodity.
    fn amount(amount: &Amount, paired: Option<&Amount>) -> Amount {
        let written = paired
            .filter(|was| was.commodity == amount.commodity)
            .and_then(|was| was.commodity_as_written.as_deref());
        match written {
            Some(written) => Amount {
                commodity: written.symbol.clone(),
                style: AmountStyle {
                    precision: amount.style.precision,
                    ..written.style.clone()
                },
                commodity_as_written: None,
                ..amount.clone()
            },
            None => amount.clone(),
        }
    }
}

/// A one-amount posting's written amounts, by part: the amount, its cost, its
/// lot cost and its balance assertion ([`Spelling`] pairs them up by part).
fn amount_slots(posting: &Posting) -> [Option<&Amount>; 4] {
    let amount = match posting.amounts.as_slice() {
        [amount] if !posting.elided => Some(amount),
        _ => None,
    };
    [
        amount,
        amount
            .and_then(|amount| amount.cost.as_deref())
            .map(|cost| &cost.amount),
        amount
            .and_then(|amount| amount.lot.as_deref())
            .and_then(|lot| lot.cost.as_ref())
            .map(|lot_cost| &lot_cost.amount),
        posting
            .balance_assertion
            .as_ref()
            .map(|assertion| &assertion.amount),
    ]
}

/// `account` as a line inside `apply account PREFIX` writes it.
///
/// # Errors
/// [`EditError::Unsupported`] when it is not under the prefix: no line in
/// that block can name it.
fn unscoped_account<'a>(account: &'a str, prefix: Option<&str>) -> Result<&'a str, EditError> {
    let Some(prefix) = prefix else {
        return Ok(account);
    };
    account
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix(':'))
        .ok_or_else(|| {
            EditError::Unsupported(format!(
                "this entry is written inside `apply account {prefix}`, so every account must \
                 start with `{prefix}:`; `{account}` does not"
            ))
        })
}

/// Whether `now` says exactly what the parsed posting `was` says: account,
/// type, status, comment, assertion, and amounts to the last decimal place
/// (with costs and lots), or both left blank.
fn same_posting(was: &Posting, now: &Posting) -> bool {
    let amounts_same = if now.amounts.is_empty() {
        was.elided
    } else {
        !was.elided
            && was.amounts.len() == now.amounts.len()
            && was.amounts.iter().zip(&now.amounts).all(|(a, b)| {
                same_written_amount(a, b)
                    && match (a.cost.as_deref(), b.cost.as_deref()) {
                        (None, None) => true,
                        (Some(x), Some(y)) => {
                            x.kind == y.kind && same_written_amount(&x.amount, &y.amount)
                        }
                        _ => false,
                    }
                    && lots_equivalent(a.lot.as_deref(), b.lot.as_deref())
            })
    };
    was.status == now.status
        && was.ptype == now.ptype
        && was.account == now.account
        && was.comment == now.comment
        && assertions_equivalent(
            was.balance_assertion.as_ref(),
            now.balance_assertion.as_ref(),
        )
        && amounts_same
}

/// Same commodity, same value, same number of places: what the line shows.
fn same_written_amount(a: &Amount, b: &Amount) -> bool {
    a.commodity == b.commodity && a.quantity == b.quantity && a.quantity.places == b.quantity.places
}

/// A header line rebuilt from `txn`, but keeping the ORIGINAL line's own date
/// token instead of the normalized ISO form (DL-6).
///
/// [`format_header`] renders `txn.date`, which the parser has already normalized
/// to `YYYY-MM-DD`. Asking for a status change on `2026/01/01 * (42) Payee`
/// therefore rewrote the date as well, giving `2026-01-01 ! (42) Payee` — valid
/// hledger, but an unrequested restyling of a line the user wanted exactly one
/// character changed on. That matters beyond taste: it makes a one-character
/// edit show up in `git diff`, and it silently converts a journal written in one
/// date style into a mixed one.
///
/// The date token is the header's first whitespace-delimited token (`DATE` or
/// `DATE=DATE2`) in the original and in the rebuild alike, so carrying the
/// original's across is a pure substitution — the dates cannot change here,
/// because their bytes are never regenerated.
fn rebuild_header(
    txn: &Transaction,
    lines: &Lines,
    header_line0: usize,
) -> Result<String, EditError> {
    let original = lines.text(header_line0).ok_or_else(|| {
        EditError::Internal(format!("header line {header_line0} is out of range"))
    })?;
    let rebuilt = format_header(txn);
    Ok(
        match (
            strip_terminator(&original).split_whitespace().next(),
            rebuilt.split_whitespace().next(),
        ) {
            (Some(original_date), Some(rebuilt_date)) if original_date != rebuilt_date => {
                format!("{original_date}{}", &rebuilt[rebuilt_date.len()..])
            }
            _ => rebuilt,
        },
    )
}

fn format_header(txn: &Transaction) -> String {
    let mut header = txn.date.clone();
    if let Some(date2) = &txn.date2 {
        header.push('=');
        header.push_str(date2);
    }
    match txn.status {
        Status::Cleared => header.push_str(" *"),
        Status::Pending => header.push_str(" !"),
        Status::Unmarked => {}
    }
    if !txn.code.is_empty() || empty_code_needed(txn.status, &txn.description) {
        header.push_str(" (");
        header.push_str(&txn.code);
        header.push(')');
    }
    if !txn.description.is_empty() {
        header.push(' ');
        header.push_str(&txn.description);
    }
    push_comment(&mut header, same_line_comment(&txn.comment));
    header
}

/// The account field of a posting: the (bracketed, for virtuals) account name,
/// prefixed with a `*`/`!` posting status marker when present.
///
/// A lot read from a lot subaccount goes back into the account
/// ([`lot_subaccount_suffix`]).
fn account_field(posting: &Posting) -> String {
    let account = match lot_subaccount_suffix(posting) {
        Some(suffix) => format!("{}{suffix}", posting.account.0),
        None => posting.account.0.clone(),
    };
    let name = match posting.ptype {
        PostingType::Regular => account,
        PostingType::Virtual => format!("({account})"),
        PostingType::BalancedVirtual => format!("[{account}]"),
    };
    match posting.status {
        Status::Cleared => format!("* {name}"),
        Status::Pending => format!("! {name}"),
        Status::Unmarked => name,
    }
}

fn format_posting_lines(posting: &Posting, amount_col: usize, digits: Digits) -> Vec<String> {
    let field = account_field(posting);
    let comment = same_line_comment(&posting.comment);
    if posting.amounts.is_empty() {
        let mut line = format!("    {field}");
        // hledger accepts an assertion on an amount-less posting
        // (`assets:cash    = $99.00`), and dropping it here would delete the
        // user's reconciliation anchor precisely when the leg is elided — the
        // one case where nothing else on the line records the balance.
        if let Some(assertion) = &posting.balance_assertion {
            line.push_str(&render_assertion(assertion, digits));
        }
        push_comment(&mut line, comment);
        return vec![line];
    }
    let lot_in_account = lot_subaccount_suffix(posting).is_some();
    posting
        .amounts
        .iter()
        .enumerate()
        .map(|(idx, amount)| {
            let pad = amount_col.saturating_sub(field.chars().count()) + 2;
            let mut line = format!(
                "    {field}{}{}",
                " ".repeat(pad),
                render_posting_amount(amount, lot_in_account, digits)
            );
            if idx == 0
                && let Some(assertion) = &posting.balance_assertion
            {
                line.push_str(&render_assertion(assertion, digits));
            }
            // A posting is a single source line in hledger, so its comment rides
            // the first amount line (after any balance assertion).
            if idx == 0 {
                push_comment(&mut line, comment);
            }
            line
        })
        .collect()
}

/// Append `  ; comment` to `line` when `comment` is non-empty, matching the
/// header comment's two-space separator. A no-op for an empty comment.
fn push_comment(line: &mut String, comment: &str) {
    if !comment.is_empty() {
        line.push_str("  ; ");
        line.push_str(comment);
    }
}

/// The lines of a stored comment, without the one trailing `\n` the model ends
/// every comment with.
///
/// The model keeps a comment the way hledger does: its lines joined by `\n`,
/// the FIRST being the same-line comment (empty when there was none), the rest
/// one indented `; …` line each. Writing the whole string after a single `  ; `
/// put every line past the first at column 0, where it re-reads as top-level
/// journal syntax — a comment of `x\nalias /.*/=expenses:junk` landed a live
/// `alias` directive.
fn comment_lines(comment: &str) -> impl Iterator<Item = &str> {
    comment
        .strip_suffix('\n')
        .unwrap_or(comment)
        .split('\n')
        .map(str::trim)
}

/// The part of a stored comment that rides its owner's own line.
fn same_line_comment(comment: &str) -> &str {
    comment_lines(comment).next().unwrap_or_default()
}

/// Append every line of `comment` after its first to `out`, each as its own
/// indented `; …` line, which the parser attaches back to the same owner (the
/// header before any posting, else the posting just written). No line of a
/// comment can reach column 0 this way, so none can become a directive.
///
/// A header-only rewrite ([`rebuild_header`]) deliberately does not call this:
/// the continuation lines are already in the file below the line it replaces.
fn push_continuation_lines(out: &mut String, comment: &str) {
    for line in comment_lines(comment).skip(1) {
        out.push_str("    ;");
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
}

// ---------------------------------------------------------------------------
// Surgical batch edits
// ---------------------------------------------------------------------------

/// One entry of a batch: the transaction, the fingerprint to check (none for
/// the single-op methods), and its ops.
pub(crate) type BatchEntry<'a> = (Tindex, Option<&'a Fingerprint>, &'a [EditOp]);

/// One transaction's planned rewrite: its new source text, and what the
/// reparse must read back from it.
struct Rewrite {
    text: String,
    expected: Expected,
}

/// What an edited transaction must look like after the reparse.
struct Expected {
    /// The transaction as the ops describe it: the original with each header,
    /// account, comment and assertion change applied, or a replacement body.
    model: Transaction,
    /// A [`EditOp::Replace`] re-rendered it, so it is held to the round-trip
    /// guard rather than to "every untouched field is identical".
    replaced: bool,
    /// The last value asked of each tag an op named (`None`: absent).
    tags: Vec<(String, Option<String>)>,
    /// Tag values an [`EditOp::AddTxnTagValue`] added. The transaction's
    /// other tags must read back as before plus exactly these, as a multiset
    /// (an appended value may read back ahead of one on a `;` line below).
    added_tags: Vec<(String, String)>,
    /// The free-text lines asked of the transaction comment, if an op set it
    /// ([`comment_free_text`]'s form).
    comment: Option<Vec<String>>,
    /// An [`EditOp::SetHeaderComment`] wrote the model's comment and tags,
    /// which must read back as they are there.
    header_comment: bool,
    /// The postings a posting-tag op touched, with the tag names it touched.
    /// Their comment is held to the model's with those tags taken out
    /// ([`comment_without_tags`]), and their tags to the model's as a
    /// multiset (a tag appended to the same-line comment reads back ahead of
    /// any on the `;` lines under it), rather than to the exact text.
    tagged_postings: HashMap<usize, Vec<String>>,
    /// The postings an [`EditOp::ReplacePostings`] rendered: held to their
    /// account, type, status, amount by value and tags, not their text.
    rendered: Vec<usize>,
    /// An [`EditOp::SetText`] wrote the whole text: the model is that text
    /// parsed on its own, and only the written postings are compared.
    restored: bool,
}

impl Expected {
    /// Hold `parsed` (the reparse of the rewrite of `original`, an entry of
    /// `journal`) to the ops.
    fn check(
        &self,
        journal: &Journal,
        original: &Transaction,
        parsed: &Transaction,
    ) -> Result<(), EditError> {
        let mismatch = |difference: Option<Box<Mismatch>>| match difference {
            Some(difference) => Err(EditError::RoundTripMismatch(Some(difference))),
            None => Ok(()),
        };
        if self.restored {
            let written = Transaction {
                postings: parsed
                    .postings
                    .iter()
                    .filter(|p| p.generated.is_none())
                    .cloned()
                    .collect(),
                ..parsed.clone()
            };
            require_balanced_in(journal, parsed)?;
            return mismatch(
                transaction_difference(&self.model, &written)
                    .or_else(|| Mismatch::of(None, "tags", &self.model.tags, &parsed.tags, debug)),
            );
        }
        if self.replaced {
            require_balanced_in(journal, parsed)?;
            let (want, got) = self.without_op_comments(parsed);
            mismatch(transaction_difference(&want, &got))?;
        } else {
            // A surgical edit moves nothing it did not name: every header
            // field and posting reads back as the model says, which is the
            // original wherever no op touched it.
            mismatch(
                header_difference(&self.model, parsed)
                    .or_else(|| {
                        let set = self.header_comment.then_some(());
                        set.and_then(|()| {
                            comment_difference(None, &self.model.comment, &parsed.comment)
                        })
                    })
                    .or_else(|| posting_count_difference(&self.model, parsed))
                    .or_else(|| self.postings_difference(parsed))
                    .or_else(|| self.tags_difference(original, parsed)),
            )?;
        }
        let tags_read_back = self.tags.iter().find_map(|(name, value)| {
            let found = parsed
                .tags
                .iter()
                .find(|(tag, _)| tag == name)
                .map(|(_, v)| v.as_str());
            Mismatch::of(None, "tag", &value.as_deref(), &found, |value| {
                value.map_or_else(|| "absent".to_string(), |v| format!("{name}:{v}"))
            })
        });
        let comment_read_back = self.comment.as_ref().and_then(|lines| {
            Mismatch::of(
                None,
                "comment",
                lines,
                &comment_free_text(&parsed.comment),
                debug,
            )
        });
        mismatch(tags_read_back.or(comment_read_back))
    }

    /// A surgical edit's first posting that reads back differently from the
    /// model: a rendered one by value, any other exactly.
    fn postings_difference(&self, parsed: &Transaction) -> Option<Box<Mismatch>> {
        // A [`EditOp::ReplacePostings`] may change what the elided leg is
        // inferred to be (a split that moves money, or a posting in another
        // commodity): it is still elided, and the reparse inferred it, so its
        // amount is the parser's to say. Whether the result balances is
        // checked on its own ([`check_no_new_imbalance`]).
        let inferred_may_move = !self.rendered.is_empty();
        self.model
            .postings
            .iter()
            .zip(&parsed.postings)
            .enumerate()
            .find_map(|(at, (want, got))| {
                let at_ = Some(at);
                let common = Mismatch::of(
                    at_,
                    "account",
                    want.account.0.as_str(),
                    got.account.0.as_str(),
                    quoted,
                )
                .or_else(|| Mismatch::of(at_, "type", &want.ptype, &got.ptype, debug))
                .or_else(|| Mismatch::of(at_, "status", &want.status, &got.status, debug))
                .or_else(|| {
                    Mismatch::of(at_, "elision", &want.elided, &got.elided, |e| {
                        if *e {
                            "no amount (inferred)"
                        } else {
                            "a written amount"
                        }
                        .to_string()
                    })
                })
                .or_else(|| assertion_difference(at, want, got));
                if self.rendered.contains(&at) {
                    return common
                        .or_else(|| {
                            Mismatch::unless(
                                want.amounts.is_empty()
                                    || amounts_equivalent(&want.amounts, &got.amounts),
                                at_,
                                "amount",
                                want.amounts.as_slice(),
                                got.amounts.as_slice(),
                                amounts_text,
                            )
                        })
                        .or_else(|| {
                            Mismatch::of(
                                at_,
                                "tags",
                                &sorted_tags(&want.tags),
                                &sorted_tags(&got.tags),
                                debug,
                            )
                        });
                }
                let comment = match self.tagged_postings.get(&at) {
                    Some(names) => Mismatch::of(
                        at_,
                        "comment",
                        &comment_without_tags(&want.comment, names),
                        &comment_without_tags(&got.comment, names),
                        debug,
                    )
                    .or_else(|| {
                        Mismatch::of(
                            at_,
                            "tags",
                            &sorted_tags(&want.tags),
                            &sorted_tags(&got.tags),
                            debug,
                        )
                    }),
                    None => Mismatch::of(
                        at_,
                        "comment",
                        want.comment.as_str(),
                        got.comment.as_str(),
                        quoted,
                    ),
                };
                let amount = if inferred_may_move && want.elided && got.elided {
                    None
                } else {
                    Mismatch::of(
                        at_,
                        "amount",
                        want.amounts.as_slice(),
                        got.amounts.as_slice(),
                        amounts_text,
                    )
                };
                common.or(amount).or(comment)
            })
    }

    /// The model and `parsed`, less the comment text that tag and comment ops
    /// after an [`EditOp::Replace`] changed: the model holds the replacement's
    /// own comments, and what those ops asked for is checked by itself.
    fn without_op_comments(&self, parsed: &Transaction) -> (Transaction, Transaction) {
        let header_touched =
            !self.tags.is_empty() || !self.added_tags.is_empty() || self.comment.is_some();
        let strip = |txn: &Transaction| {
            let mut txn = txn.clone();
            if header_touched {
                txn.comment.clear();
            }
            for (&at, names) in &self.tagged_postings {
                if let Some(posting) = txn.postings.get_mut(at) {
                    let (first, rest) = comment_without_tags(&posting.comment, names);
                    posting.comment = std::iter::once(first)
                        .chain(rest)
                        .collect::<Vec<_>>()
                        .join("\n");
                    posting.date = None;
                    posting.date2 = None;
                }
            }
            txn
        };
        (strip(&self.model), strip(parsed))
    }

    /// The transaction's tags no op named must read back as before (plus
    /// any an [`EditOp::AddTxnTagValue`] added).
    fn tags_difference(
        &self,
        original: &Transaction,
        parsed: &Transaction,
    ) -> Option<Box<Mismatch>> {
        let untouched = |txn: &'_ Transaction| -> Vec<(String, String)> {
            txn.tags
                .iter()
                .filter(|(name, _)| !self.tags.iter().any(|(asked, _)| asked == name))
                .cloned()
                .collect()
        };
        let mut want = untouched(if self.header_comment {
            &self.model
        } else {
            original
        });
        want.extend(self.added_tags.iter().cloned());
        let got = untouched(parsed);
        if self.added_tags.is_empty() {
            Mismatch::of(None, "tags", &want, &got, debug)
        } else {
            Mismatch::of(None, "tags", &sorted_tags(&want), &sorted_tags(&got), debug)
        }
    }
}

/// `tags` in a canonical order, for comparing them as a multiset.
fn sorted_tags(tags: &[(String, String)]) -> Vec<&(String, String)> {
    let mut sorted: Vec<&(String, String)> = tags.iter().collect();
    sorted.sort();
    sorted
}

/// A stored posting comment with every tag in `names` removed (as
/// [`upsert_tag`] removes one): its same-line part, and its other lines with
/// the empty ones dropped — a `;` line a tag op emptied is deleted from the
/// file, so it must not count as a difference.
fn comment_without_tags(comment: &str, names: &[String]) -> (String, Vec<String>) {
    let strip = |line: &str| {
        names
            .iter()
            .fold(line.to_string(), |mut line, name| {
                loop {
                    let next = upsert_tag(&line, name, None);
                    if next == line {
                        break line;
                    }
                    line = next;
                }
            })
            .trim()
            .to_string()
    };
    let mut lines = comment_lines(comment);
    let first = lines.next().map(strip).unwrap_or_default();
    let rest = lines.map(strip).filter(|line| !line.is_empty()).collect();
    (first, rest)
}

/// The non-tag, non-empty comma segments of a comment, trimmed — the part a
/// [`EditOp::SetTxnComment`] owns on one line.
pub(crate) fn free_text(comment: &str) -> Vec<&str> {
    comment
        .split(',')
        .filter(|segment| tag_in_segment(segment).is_none())
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// The FREE TEXT of a stored transaction comment, one entry per comment line
/// that has any: each line's [`free_text`] joined with `", "`. Lines holding
/// only tags (or nothing) are skipped. This is exactly what
/// [`EditOp::SetTxnComment`] reads and writes, and what the SPA's
/// `commentFreeText` shows (`web/src/lib/api/editMapping.ts`).
fn comment_free_text(comment: &str) -> Vec<String> {
    comment_lines(comment)
        .map(|line| free_text(line).join(", "))
        .filter(|line| !line.is_empty())
        .collect()
}

/// The lines of a comment as an op hands it over: split on `\n` (a `\r\n`
/// counts as one break), each trimmed. A `\r` anywhere else is refused, as a
/// line break the journal's line numbering would not see.
fn op_comment_lines(text: &str) -> Result<Vec<String>, EditError> {
    text.split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.contains('\r') {
                return Err(EditError::Unsupported(
                    "a comment cannot contain a bare carriage return".to_string(),
                ));
            }
            Ok(line.trim().to_string())
        })
        .collect()
}

/// [`op_comment_lines`] for a transaction comment's free text, each line in
/// the form [`comment_free_text`] reads back: its comma segments trimmed,
/// empty ones dropped, rejoined with `", "`. Blank lines carry no free text,
/// so they are dropped, and a line hledger would read as a tag is refused —
/// tags are set with [`EditOp::SetTxnTag`].
fn free_text_lines(text: &str) -> Result<Vec<String>, EditError> {
    let lines: Vec<String> = op_comment_lines(text)?;
    if lines.iter().any(|line| !parse_tags(line).is_empty()) {
        return Err(EditError::Unsupported(
            "the comment would be read as a tag (`name:value`); set tags separately".to_string(),
        ));
    }
    Ok(lines
        .iter()
        .map(|line| free_text(line).join(", "))
        .filter(|line| !line.is_empty())
        .collect())
}

/// [`op_comment_lines`] for a posting comment, positional: line 0 is the
/// same-line comment (empty: none), each later line one `;` line under the
/// posting. Trailing blank lines say nothing and are dropped.
fn posting_comment_lines(text: Option<&str>) -> Result<Vec<String>, EditError> {
    let mut lines = op_comment_lines(text.unwrap_or_default())?;
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    Ok(lines)
}

/// A comment's lines in the model's stored form ([`Posting::comment`]): joined
/// with `\n`, with a trailing `\n`, or empty.
fn stored_comment(lines: &[String]) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", lines.join("\n"))
    }
}

/// Build `txn`'s new source text from `old` (its current span text), applying
/// `ops` in order, and record what the reparse must show. `terminator` is the
/// file's line ending, for the lines a replace renders and a comment op adds.
/// `journal` is the books `txn` is in, for the balance check of a replaced body,
/// `types` says which of its accounts a bank keeps a record of, and `figures`
/// how a balance it asserts is written.
fn rewrite_transaction(
    journal: &Journal,
    txn: &Transaction,
    old: &str,
    ops: &[EditOp],
    terminator: &str,
    types: &MoneyAccounts<'_>,
    figures: Figures,
) -> Result<Rewrite, EditError> {
    let mut text = old.to_string();
    let mut expected = Expected {
        model: txn.clone(),
        replaced: false,
        tags: Vec::new(),
        added_tags: Vec::new(),
        comment: None,
        header_comment: false,
        tagged_postings: HashMap::new(),
        rendered: Vec::new(),
        restored: false,
    };
    for (at, op) in ops.iter().enumerate() {
        match op {
            EditOp::Replace(body) | EditOp::ReplaceWithLots(body) => {
                let lots_as_given = matches!(op, EditOp::ReplaceWithLots(_));
                if at != 0 {
                    return Err(EditError::Unsupported(
                        "a replace must be the first edit of its transaction".to_string(),
                    ));
                }
                if body.postings.iter().any(|p| p.amounts.len() > 1) {
                    return Err(EditError::Unsupported(
                        "a posting carries multiple commodity amounts".to_string(),
                    ));
                }
                let written = written_postings(txn);
                let body = match restore_lots(&written, &body.postings) {
                    Some(postings) if !lots_as_given => Transaction {
                        postings,
                        ..(**body).clone()
                    },
                    _ => (**body).clone(),
                };
                if !lots_as_given {
                    refuse_lot_loss(&written, &body.postings)?;
                }
                require_balanced_in(journal, &body)?;
                text = with_line_terminator(&render_replacement(txn, old, &body)?, terminator);
                expected.model = body;
                // What the reparse will say: a posting written with no amount
                // comes back elided, and one with an amount does not.
                for posting in &mut expected.model.postings {
                    posting.elided = posting.amounts.is_empty();
                }
                expected.replaced = true;
            }
            EditOp::ReplacePostings { postings, with } => {
                if postings.is_empty()
                    || with.is_empty()
                    || postings.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err(EditError::Unsupported(
                        "a posting replacement names its postings in ascending order, once \
                         each, and writes at least one in their place"
                            .to_string(),
                    ));
                }
                if !expected.tagged_postings.is_empty() || !expected.rendered.is_empty() {
                    return Err(EditError::Unsupported(
                        "a posting replacement must come before any other posting edit of its \
                         transaction"
                            .to_string(),
                    ));
                }
                for posting in with {
                    refuse_line_breaks("an account", &posting.account.0)?;
                    if posting.amounts.len() > 1 || posting.generated.is_some() {
                        return Err(EditError::Unsupported(
                            "a replacement posting carries one amount and is written".to_string(),
                        ));
                    }
                }
                for &posting in postings {
                    written_posting(&mut expected.model, txn.index, posting)?;
                }
                let replaced: Vec<&Posting> = postings
                    .iter()
                    .filter_map(|&at| expected.model.postings.get(at))
                    .collect();
                let restored = restore_lots(&replaced, with);
                let with = restored.as_deref().unwrap_or(with);
                refuse_lot_loss(&replaced, with)?;
                let spelled = Spelling::of(txn).postings(with, &replaced)?;
                text = rewrite_postings(&text, postings, &spelled, terminator)?;
                let first = postings[0];
                for &posting in postings.iter().rev() {
                    expected.model.postings.remove(posting);
                }
                for (k, posting) in with.iter().enumerate() {
                    let mut posting = posting.clone();
                    posting.elided = posting.amounts.is_empty();
                    posting.tags = comment_lines(&posting.comment)
                        .flat_map(parse_tags)
                        .collect();
                    expected.model.postings.insert(first + k, posting);
                    expected.rendered.push(first + k);
                }
            }
            EditOp::SetText(body) => {
                if at != 0 || ops.len() != 1 {
                    return Err(EditError::Unsupported(
                        "a text restore must be its transaction's only edit".to_string(),
                    ));
                }
                expected.model = restorable(body)?;
                expected.restored = true;
                text = if body.ends_with('\n') || !old.ends_with('\n') {
                    body.clone()
                } else {
                    format!("{body}{terminator}")
                };
            }
            EditOp::SetDescription(description) => {
                refuse_line_breaks("a description", description)?;
                expected.model.description.clone_from(description);
                text = rewrite_header(&text, &expected.model, None)?;
            }
            EditOp::SetDate(date) => {
                check_iso_date("date", date)?;
                let (primary, secondary) = date_token(&text);
                let token = match secondary {
                    Some(secondary) => format!("{}={secondary}", date_like(date, primary)),
                    None => date_like(date, primary),
                };
                expected.model.date.clone_from(date);
                text = rewrite_header(&text, &expected.model, Some(&token))?;
            }
            EditOp::SetDate2(date2) => {
                if let Some(date2) = date2 {
                    check_iso_date("secondary date", date2)?;
                }
                let (primary, secondary) = date_token(&text);
                let token = match date2 {
                    Some(date2) => {
                        format!(
                            "{primary}={}",
                            date_like(date2, secondary.unwrap_or(primary))
                        )
                    }
                    None => primary.to_string(),
                };
                expected.model.date2.clone_from(date2);
                text = rewrite_header(&text, &expected.model, Some(&token))?;
            }
            EditOp::SetStatus(status) => {
                expected.model.status = *status;
                text = rewrite_header(&text, &expected.model, None)?;
            }
            EditOp::SetPostingStatus { posting, status } => {
                written_posting(&mut expected.model, txn.index, *posting)?;
                let was = expected.model.clone();
                settle_status(&mut expected.model, *posting, *status, &|account| {
                    types.is_money(account)
                });
                if expected.model.status != was.status {
                    text = rewrite_header(&text, &expected.model, None)?;
                }
                for (at, (was, now)) in was
                    .postings
                    .iter()
                    .zip(&expected.model.postings)
                    .enumerate()
                {
                    if was.status != now.status {
                        text = rewrite_posting_mark(&text, at, now.status)?;
                    }
                }
            }
            EditOp::SetCode(code) => {
                if let Some(code) = code {
                    check_code(code)?;
                }
                expected.model.code = code.clone().unwrap_or_default();
                text = rewrite_header(&text, &expected.model, None)?;
            }
            EditOp::SetPostingAccount { posting, account } => {
                refuse_line_breaks("an account", account)?;
                let spelled = Spelling::of(txn).account(account, None)?;
                let target = written_posting(&mut expected.model, txn.index, *posting)?;
                let current = target
                    .account_as_written
                    .as_deref()
                    .unwrap_or(&target.account.0);
                text = rewrite_posting_account(&text, *posting, current, &spelled)?;
                target.account_as_written = (spelled != *account).then_some(spelled);
                target.account = AccountName(account.clone());
            }
            EditOp::SetPostingComment { posting, comment } => {
                let lines = posting_comment_lines(comment.as_deref())?;
                let target = written_posting(&mut expected.model, txn.index, *posting)?;
                text = rewrite_posting_comment(&text, *posting, &lines, terminator)?;
                target.comment = stored_comment(&lines);
                target.tags = lines.iter().flat_map(|line| parse_tags(line)).collect();
            }
            EditOp::SetPostingTag {
                posting,
                name,
                value,
            } => {
                let edit = PostingTagEdit::Set(value.as_deref());
                text = edit_posting_tag(&mut expected, txn.index, &text, *posting, name, edit)?;
            }
            EditOp::AddPostingTagValue {
                posting,
                name,
                value,
            } => {
                let edit = PostingTagEdit::Add(value);
                text = edit_posting_tag(&mut expected, txn.index, &text, *posting, name, edit)?;
            }
            EditOp::RemovePostingTagValue {
                posting,
                name,
                value,
            } => {
                let edit = PostingTagEdit::Remove(value);
                text = edit_posting_tag(&mut expected, txn.index, &text, *posting, name, edit)?;
            }
            EditOp::RemovePostingAssertion { posting } => {
                let target = written_posting(&mut expected.model, txn.index, *posting)?;
                text = rewrite_posting_assertion(&text, *posting)?;
                target.balance_assertion = None;
            }
            EditOp::SetAssertedQuantity { posting, quantity } => {
                let target = written_posting(&mut expected.model, txn.index, *posting)?;
                let Some(assertion) = &mut target.balance_assertion else {
                    return Err(EditError::Unsupported(
                        "the posting asserts no balance".to_string(),
                    ));
                };
                let amount = &mut assertion.amount;
                let places = amount.style.precision.max(quantity.normalized().places);
                amount.quantity = quantity.rounded(places)?;
                text = rewrite_asserted_quantity(&text, *posting, amount, figures)?;
            }
            EditOp::SetTxnTag { name, value } => {
                check_tag(name, value.as_deref())?;
                text = rewrite_txn_tag(&text, name, value.as_deref())?;
                expected.tags.retain(|(asked, _)| asked != name);
                expected.tags.push((name.clone(), value.clone()));
            }
            EditOp::AddTxnTagValue { name, value } => {
                check_tag(name, Some(value))?;
                let present = txn.tags.iter().any(|(tag, v)| tag == name && v == value)
                    || expected
                        .added_tags
                        .iter()
                        .any(|(tag, v)| tag == name && v == value);
                if !present {
                    text = append_txn_tag(&text, name, value)?;
                    expected.added_tags.push((name.clone(), value.clone()));
                }
            }
            EditOp::SetHeaderComment(comment) => {
                refuse_line_breaks("a comment", comment)?;
                let comment = comment.trim();
                text = rewrite_header_comment(&text, comment)?;
                let below = expected.model.comment.split_once('\n');
                let below = below.map_or("", |(_, below)| below);
                expected.model.comment = format!("{comment}\n{below}");
                expected.model.tags = comment_lines(&expected.model.comment)
                    .flat_map(parse_tags)
                    .collect();
                expected.header_comment = true;
            }
            EditOp::SetTxnComment(comment) => {
                let lines = free_text_lines(comment)?;
                text = rewrite_txn_comment(&text, &lines, terminator)?;
                expected.comment = Some(lines);
            }
        }
    }
    Ok(Rewrite { text, expected })
}

/// Which of a journal's accounts are assets or liabilities, worked out when
/// first asked.
struct MoneyAccounts<'j> {
    journal: &'j Journal,
    declared: std::cell::OnceCell<BTreeMap<String, AccountType>>,
}

impl<'j> MoneyAccounts<'j> {
    fn of(journal: &'j Journal) -> Self {
        Self {
            journal,
            declared: std::cell::OnceCell::new(),
        }
    }

    fn is_money(&self, account: &str) -> bool {
        let declared = self
            .declared
            .get_or_init(|| declared_types(&account_decls_from(&self.journal.accounts)));
        let kind = resolve_account_type(account, declared);
        is_category(kind, AccountType::Asset) || is_category(kind, AccountType::Liability)
    }
}

/// Give the `posting`-th posting of `model` the status `status`, by the rule
/// [`EditOp::SetPostingStatus`] states.
fn settle_status(
    model: &mut Transaction,
    posting: usize,
    status: Status,
    is_money: &dyn Fn(&str) -> bool,
) {
    let entry = model.status;
    let counts_as = |posting: &Posting| match posting.status {
        Status::Unmarked => entry,
        own => own,
    };
    if counts_as(&model.postings[posting]) == status {
        return;
    }
    let speaks: Vec<bool> = model
        .postings
        .iter()
        .enumerate()
        .map(|(at, p)| at == posting || (p.ptype == PostingType::Regular && is_money(&p.account.0)))
        .collect();
    let sides = || (0..speaks.len()).filter(|&at| speaks[at]);
    if sides().all(|at| at == posting || counts_as(&model.postings[at]) == status) {
        model.status = status;
        for at in sides() {
            model.postings[at].status = Status::Unmarked;
        }
        return;
    }
    if status == Status::Unmarked && entry != Status::Unmarked {
        model.status = Status::Unmarked;
        for at in sides().filter(|&at| at != posting) {
            let side = &mut model.postings[at];
            if side.status == Status::Unmarked {
                side.status = entry;
            }
        }
    }
    let own = if status == model.status {
        Status::Unmarked
    } else {
        status
    };
    model.postings[posting].status = own;
}

/// `text` with the `posting`-th posting line's own `*` or `!` set to `status`.
fn rewrite_posting_mark(text: &str, posting: usize, status: Status) -> Result<String, EditError> {
    let mut lines = span_lines(text);
    let at = posting_line_at(&lines, posting)?;
    let content = &lines[at].content;
    let indent = indent_of(content);
    let rest = &content[indent.len()..];
    let rest = match rest.strip_prefix(['*', '!']) {
        Some(rest) => rest.trim_start_matches([' ', '\t']),
        None => rest,
    };
    let mark = match status {
        Status::Cleared => "* ",
        Status::Pending => "! ",
        Status::Unmarked => "",
    };
    lines[at].content = format!("{indent}{mark}{rest}");
    Ok(join_span(&lines))
}

/// `text` with the written postings `postings` (ascending) — each one's line
/// and the `;` lines under it — replaced by `with`, rendered as
/// [`format_transaction`] renders postings (aligned among themselves), in
/// the place of the first. Every other line is kept byte for byte.
fn rewrite_postings(
    text: &str,
    postings: &[usize],
    with: &[Posting],
    terminator: &str,
) -> Result<String, EditError> {
    let mut lines = span_lines(text);
    let mut ranges = Vec::with_capacity(postings.len());
    for &posting in postings {
        let at = posting_line_at(&lines, posting)?;
        let end = (at + 1..lines.len())
            .take_while(|&line| is_comment_content(&lines[line].content))
            .last()
            .unwrap_or(at);
        ranges.push(at..=end);
    }
    let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else {
        return Err(EditError::Internal("no posting to replace".to_string()));
    };
    let first = *first.start();
    let last_end = lines[*last.end()].end.clone();
    for range in ranges.iter().rev() {
        lines.drain(range.clone());
    }
    let amount_col = with
        .iter()
        .filter(|p| !p.amounts.is_empty())
        .map(|p| account_field(p).chars().count())
        .max()
        .unwrap_or(0);
    let mut rendered: Vec<String> = Vec::new();
    for posting in with {
        rendered.extend(format_posting_lines(posting, amount_col, Digits::Plain));
        for line in comment_lines(&posting.comment).skip(1) {
            rendered.push(if line.is_empty() {
                "    ;".to_string()
            } else {
                format!("    ; {line}")
            });
        }
    }
    let at_end = first == lines.len();
    let count = rendered.len();
    let new_lines = rendered
        .into_iter()
        .enumerate()
        .map(|(k, content)| SpanLine {
            content,
            end: if at_end && k + 1 == count {
                last_end.clone()
            } else {
                terminator.to_string()
            },
        });
    lines.splice(first..first, new_lines);
    Ok(join_span(&lines))
}

/// A transaction the editor is about to CREATE, with the amountless leg
/// beside any lot written out ([`crate::lot_writer::with_explicit_balancing_leg`]):
/// hledger 2 gives an amountless equity leg the lot's units where Ledgeline
/// infers its cost, so a new entry never leaves that to inference.
fn balancing_leg_written(txn: &Transaction) -> Result<Cow<'_, Transaction>, EditError> {
    crate::lot_writer::with_explicit_balancing_leg(txn)
        .map_err(|error| EditError::Unsupported(error.to_string()))
}

/// `body` parsed on its own as the one transaction an [`EditOp::SetText`]
/// restores: a date line, then only indented lines with no blank line among
/// them (so nothing in it can be a directive or a second transaction).
fn restorable(body: &str) -> Result<Transaction, EditError> {
    let refuse = |why: &str| Err(EditError::Unsupported(format!("a restored text {why}")));
    let mut lines = body.trim_end_matches(['\n', '\r']).split('\n');
    if !lines
        .next()
        .is_some_and(|header| header.starts_with(|c: char| c.is_ascii_digit()))
    {
        return refuse("must start with its date line");
    }
    if lines.any(|line| {
        let line = line.trim_end_matches('\r');
        line.trim().is_empty() || !line.starts_with([' ', '\t'])
    }) {
        return refuse("may hold only its own indented lines after the date line");
    }
    let parsed = crate::parse::parse_journal(body, "restore.journal").map_err(|error| {
        EditError::Unsupported(format!("a restored text does not parse: {error}"))
    })?;
    match parsed.transactions.as_slice() {
        [txn] => Ok(txn.clone()),
        _ => refuse("must be exactly one transaction"),
    }
}

/// The `posting`-th written posting of `model`, which an op may address: a
/// posting an `=` rule generated is the rule's output, not the file's.
fn written_posting(
    model: &mut Transaction,
    txn: Tindex,
    posting: usize,
) -> Result<&mut Posting, EditError> {
    model
        .postings
        .get_mut(posting)
        .filter(|p| p.generated.is_none())
        .ok_or(EditError::PostingNotFound {
            txn: txn.0,
            posting,
        })
}

/// Refuse anything but a real calendar date written `YYYY-MM-DD`.
fn check_iso_date(what: &str, value: &str) -> Result<(), EditError> {
    if crate::parse::is_iso_date(value) {
        Ok(())
    } else {
        Err(EditError::Unsupported(format!(
            "the {what} `{value}` is not a calendar date written YYYY-MM-DD"
        )))
    }
}

/// Refuse a code hledger (or this parser) would not read back as written.
/// hledger takes everything up to the first `)`, so a code may hold spaces
/// and `(`, but not `)`; the header's comment starts at the first `;`, so not
/// that either. An empty or space-padded code is refused rather than guessed
/// at — removing a code is `SetCode(None)`.
fn check_code(code: &str) -> Result<(), EditError> {
    refuse_line_breaks("a code", code)?;
    if code.is_empty() || code.trim() != code {
        return Err(EditError::Unsupported(
            "a code cannot be empty or start or end with a space; remove it instead".to_string(),
        ));
    }
    if code.contains([')', ';']) {
        return Err(EditError::Unsupported(format!(
            "the code `{code}` cannot hold `)` or `;`: the code ends at the first `)`, and `;` \
             starts the header's comment"
        )));
    }
    Ok(())
}

/// The header's date token (`DATE` or `DATE=DATE2`), split at its `=`: the
/// first whitespace-delimited token of `text`'s first line, as the parser
/// reads it.
fn date_token(text: &str) -> (&str, Option<&str>) {
    let token = text.split_whitespace().next().unwrap_or_default();
    match token.split_once('=') {
        Some((primary, secondary)) => (primary, Some(secondary)),
        None => (token, None),
    }
}

/// The ISO date `iso` written with the separator `like` uses — `/`, `.` or
/// `-` — so a journal written `2026/01/05` stays in one style.
fn date_like(iso: &str, like: &str) -> String {
    match like.chars().find(|c| matches!(c, '/' | '.')) {
        Some(separator) => iso.replace('-', &separator.to_string()),
        None => iso.to_string(),
    }
}

/// Refuse a value that would split the line it is written on.
fn refuse_line_breaks(what: &str, value: &str) -> Result<(), EditError> {
    if value.contains(['\n', '\r']) {
        return Err(EditError::Unsupported(format!(
            "{what} cannot contain a line break"
        )));
    }
    Ok(())
}

/// Refuse a tag hledger could not read back as written: a name must be one
/// word with no `:`/`,`/`;`, and a value runs to the next comma, so it cannot
/// hold one — nor leading or trailing space, which the parser trims.
fn check_tag(name: &str, value: Option<&str>) -> Result<(), EditError> {
    if name.is_empty() || name.contains(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | ';'))
    {
        return Err(EditError::Unsupported(format!(
            "`{name}` is not a tag name hledger can read"
        )));
    }
    if let Some(value) = value {
        refuse_line_breaks("a tag value", value)?;
        if value.contains(',') || value.trim() != value {
            return Err(EditError::Unsupported(format!(
                "the tag value `{value}` cannot hold a comma or leading/trailing spaces"
            )));
        }
    }
    Ok(())
}

/// `rope` with chars `[start, end)` replaced by `with`, as a string.
fn spliced(rope: &Rope, start: usize, end: usize, with: &str) -> String {
    let mut edited = rope.clone();
    edited.remove(start..end);
    edited.insert(start, with);
    edited.to_string()
}

/// `text` (a transaction's span, header on its first line) with the header
/// rebuilt from `model`'s date, status, code and description.
///
/// The part before the comment is rebuilt exactly as
/// [`JournalEditor::set_description`] rebuilds it, but its date token is
/// `token` — or, when `None`, the line's own, byte for byte (DL-6) — and the
/// comment, with the whitespace in front of it, is carried across untouched
/// rather than re-rendered.
fn rewrite_header(
    text: &str,
    model: &Transaction,
    token: Option<&str>,
) -> Result<String, EditError> {
    let rope = Rope::from_str(text);
    let lines = Lines::new(&rope);
    let (start, end) = lines.content_range(0)?;
    let content = rope.slice(start..end).to_string();
    let (before, comment) = split_header_comment(&content);
    let gap = &before[before.trim_end().len()..];
    let bare = Transaction {
        comment: String::new(),
        ..model.clone()
    };
    let rebuilt = format_header(&bare);
    let rebuilt_token = rebuilt.split_whitespace().next().unwrap_or_default();
    let token = token.unwrap_or_else(|| before.split_whitespace().next().unwrap_or(rebuilt_token));
    let mut header = format!("{token}{}", &rebuilt[rebuilt_token.len()..]);
    if let Some(comment) = comment {
        header.push_str(gap);
        header.push(';');
        header.push_str(comment);
    }
    Ok(spliced(&rope, start, end, &header))
}

/// `text` with the `posting`-th posting line's account token `current`
/// replaced by `account` ([`locate_account_token`]).
fn rewrite_posting_account(
    text: &str,
    posting: usize,
    current: &str,
    account: &str,
) -> Result<String, EditError> {
    let rope = Rope::from_str(text);
    let lines = Lines::new(&rope);
    let line0 = nth_posting_line(&lines, 0, lines.len(), posting).ok_or_else(|| {
        EditError::Internal(format!(
            "could not locate posting #{posting} in its transaction"
        ))
    })?;
    let (start, end) = locate_account_token(&lines, line0, current)?;
    Ok(spliced(&rope, start, end, account))
}

/// The lines of a transaction's span whose comments belong to the TRANSACTION:
/// the header, then every `;` line above the first posting (PARSE-7 attaches
/// later ones to the posting before them).
fn header_block(lines: &Lines) -> Vec<usize> {
    std::iter::once(0)
        .chain(
            (1..lines.len())
                .take_while(|&line0| !lines.is_posting(line0))
                .filter(|&line0| {
                    lines
                        .text(line0)
                        .is_some_and(|text| text.trim_start().starts_with(';'))
                }),
        )
        .collect()
}

/// The byte offset of the `;` that starts the comment of one line of a
/// transaction, `header` saying whether it is the first (whose code may hold
/// a `;` of its own).
fn comment_start(content: &str, header: bool) -> Option<usize> {
    let (before, comment) = if header {
        split_header_comment(content)
    } else {
        split_comment(content)
    };
    comment.map(|_| before.len())
}

/// The comment of `line0` (everything after its [`comment_start`]) and that
/// `;`'s byte offset in the line's content, plus the content itself.
fn line_comment(lines: &Lines, line0: usize) -> Option<(String, usize)> {
    let content = strip_terminator(&lines.text(line0)?).to_string();
    let semi = comment_start(&content, line0 == 0)?;
    Some((content, semi))
}

/// Whether comment `body` carries a tag named `name`, by the parser's rule.
fn has_tag(body: &str, name: &str) -> bool {
    tag_segment(&body.split(',').collect::<Vec<_>>(), name).is_some()
}

/// The first comma segment of a comment that is the tag `name`.
fn tag_segment(segments: &[&str], name: &str) -> Option<usize> {
    segments
        .iter()
        .position(|segment| tag_in_segment(segment).is_some_and(|(tag, _)| tag == name))
}

/// `text` with the transaction tag `name` set to `value`, or every occurrence
/// removed for `None` (see [`JournalEditor::set_txn_tag`]).
fn rewrite_txn_tag(text: &str, name: &str, value: Option<&str>) -> Result<String, EditError> {
    let mut text = text.to_string();
    // A removal takes one occurrence per pass; a comment cannot hold more
    // tags than it has commas, so the bound is generous, never reached.
    for _ in 0..=text.matches(',').count() + text.lines().count() {
        let rope = Rope::from_str(&text);
        let lines = Lines::new(&rope);
        let hit = header_block(&lines).into_iter().find(|&line0| {
            line_comment(&lines, line0)
                .is_some_and(|(content, semi)| has_tag(&content[semi + 1..], name))
        });
        let Some(line0) = hit else {
            let Some(value) = value else {
                return Ok(text);
            };
            let (start, end) = lines.content_range(0)?;
            let content = rope.slice(start..end).to_string();
            let header = match comment_start(&content, true) {
                Some(semi) => format!(
                    "{}{}",
                    &content[..=semi],
                    upsert_tag(&content[semi + 1..], name, Some(value))
                ),
                None => format!("{}  ; {name}:{value}", content.trim_end()),
            };
            return Ok(spliced(&rope, start, end, &header));
        };
        let (start, end) = lines.content_range(line0)?;
        let (content, semi) = line_comment(&lines, line0)
            .ok_or_else(|| EditError::Internal("a tagged line lost its comment".to_string()))?;
        let body = upsert_tag(&content[semi + 1..], name, value);
        text = match (body.trim().is_empty(), line0) {
            // The header's last tag went: drop the `;` and the gap before it.
            (true, 0) => spliced(&rope, start, end, content[..semi].trim_end()),
            // A continuation line left with nothing to say goes entirely.
            (true, _) => spliced(&rope, start, lines.line_to_char(line0 + 1)?, ""),
            (false, _) => spliced(&rope, start, end, &format!("{}{body}", &content[..=semi])),
        };
        if value.is_some() {
            return Ok(text);
        }
    }
    Err(EditError::Internal(format!(
        "removing tag `{name}` did not converge"
    )))
}

/// `text` (one transaction) with `name:value` appended to the header's
/// same-line comment, or a new `"  ; name:value"` comment on the header. Every
/// existing tag, including other values of `name`, stays where it is.
fn append_txn_tag(text: &str, name: &str, value: &str) -> Result<String, EditError> {
    let rope = Rope::from_str(text);
    let lines = Lines::new(&rope);
    let (start, end) = lines.content_range(0)?;
    let content = rope.slice(start..end).to_string();
    let header = match comment_start(&content, true) {
        Some(semi) => format!(
            "{}{}",
            &content[..=semi],
            appended_tag(&content[semi + 1..], name, value)
        ),
        None => format!("{}  ; {name}:{value}", content.trim_end()),
    };
    Ok(spliced(&rope, start, end, &header))
}

/// `text` with `comment` as its header line's comment.
fn rewrite_header_comment(text: &str, comment: &str) -> Result<String, EditError> {
    let rope = Rope::from_str(text);
    let lines = Lines::new(&rope);
    let (start, end) = lines.content_range(0)?;
    let content = rope.slice(start..end).to_string();
    let header = match comment_start(&content, true) {
        Some(semi) => {
            let was = &content[semi + 1..];
            let gap = &was[..was.len() - was.trim_start().len()];
            let gap = if was.trim().is_empty() { " " } else { gap };
            format!("{}{gap}{comment}", &content[..=semi])
        }
        None => format!("{}  ; {comment}", content.trim_end()),
    };
    Ok(spliced(&rope, start, end, &header))
}

/// One line of a transaction's span: its content and its own terminator
/// (`\n`, `\r\n`, or nothing on a last line that lacks one), for the edits
/// that add or remove whole lines.
struct SpanLine {
    content: String,
    end: String,
}

/// `text` split into [`SpanLine`]s; [`join_span`] puts it back byte for byte.
fn span_lines(text: &str) -> Vec<SpanLine> {
    text.split_inclusive('\n')
        .map(|line| {
            let content = strip_terminator(line);
            SpanLine {
                content: content.to_string(),
                end: line[content.len()..].to_string(),
            }
        })
        .collect()
}

fn join_span(lines: &[SpanLine]) -> String {
    lines
        .iter()
        .flat_map(|line| [line.content.as_str(), line.end.as_str()])
        .collect()
}

/// Insert a line with `content` after `lines[at]`, ending as that line does.
/// When `lines[at]` is a last line with no terminator, it gets `terminator`
/// and the new line becomes the unterminated last one.
fn insert_line_after(lines: &mut Vec<SpanLine>, at: usize, content: String, terminator: &str) {
    let end = if lines[at].end.is_empty() {
        lines[at].end = terminator.to_string();
        String::new()
    } else {
        lines[at].end.clone()
    };
    lines.insert(at + 1, SpanLine { content, end });
}

/// [`Lines::is_posting`] over one line's content.
pub(crate) fn is_posting_content(content: &str) -> bool {
    let trimmed = content.trim_start();
    content.starts_with([' ', '\t']) && !trimmed.is_empty() && !trimmed.starts_with(';')
}

/// Whether a body line's content is an indented `;` comment line — the
/// continuation lines the parser attaches to the transaction (above the first
/// posting) or to the posting before it (PARSE-7).
fn is_comment_content(content: &str) -> bool {
    content.starts_with([' ', '\t']) && content.trim_start().starts_with(';')
}

fn indent_of(content: &str) -> &str {
    &content[..content.len() - content.trim_start().len()]
}

/// The position in `lines` of the `posting`-th posting line.
fn posting_line_at(lines: &[SpanLine], posting: usize) -> Result<usize, EditError> {
    (1..lines.len())
        .filter(|&at| is_posting_content(&lines[at].content))
        .nth(posting)
        .ok_or_else(|| {
            EditError::Internal(format!(
                "could not locate posting #{posting} in its transaction"
            ))
        })
}

/// The free text of one comment-bearing line: its [`free_text`] after its
/// [`comment_start`], joined with `", "`. Empty for a line with no comment.
fn line_free_text(content: &str, header: bool) -> String {
    comment_start(content, header)
        .map(|semi| free_text(&content[semi + 1..]).join(", "))
        .unwrap_or_default()
}

/// `content` (one comment-bearing line) with its free text set to `want` and
/// its tags kept, in their order and with their own spacing, after it.
///
/// A line whose free text already reads `want` is returned untouched. With
/// neither text nor tags left, a header line drops its `;` and the gap before
/// it, and a continuation line is deleted (`None`). A header with no comment
/// gains one written `"  ; want"`.
fn with_free_text(content: &str, want: &str, header: bool) -> Option<String> {
    let Some(semi) = comment_start(content, header) else {
        return Some(if want.is_empty() {
            content.to_string()
        } else {
            format!("{}  ; {want}", content.trim_end())
        });
    };
    let body = &content[semi + 1..];
    if free_text(body).join(", ") == want {
        return Some(content.to_string());
    }
    let parts: Vec<&str> = std::iter::once(want)
        .filter(|text| !text.is_empty())
        .chain(
            body.split(',')
                .filter(|segment| tag_in_segment(segment).is_some()),
        )
        .collect();
    if parts.is_empty() {
        return header.then(|| content[..semi].trim_end().to_string());
    }
    let lead = &body[..body.len() - body.trim_start().len()];
    let lead = if body.trim().is_empty() { " " } else { lead };
    Some(format!(
        "{}{lead}{}",
        &content[..=semi],
        parts.join(",").trim_start()
    ))
}

/// `text` with the transaction comment's free text set to `wanted`, one entry
/// per line, keeping every tag on the line it is on (see
/// [`JournalEditor::set_txn_comment`]).
///
/// The comment's lines are the header and the `;` lines above the first
/// posting. Those with free text are rewritten in order with `wanted`'s; the
/// rest of `wanted` goes on new `; text` lines after the last of them; and a
/// line whose text is no longer wanted loses it (and, holding no tag either,
/// goes). With no free text anywhere yet, the first line of `wanted` joins the
/// header's own comment, ahead of its tags.
fn rewrite_txn_comment(
    text: &str,
    wanted: &[String],
    terminator: &str,
) -> Result<String, EditError> {
    let lines = span_lines(text);
    let first_posting = (1..lines.len())
        .find(|&at| is_posting_content(&lines[at].content))
        .unwrap_or(lines.len());
    let block: Vec<usize> = std::iter::once(0)
        .chain((1..first_posting).filter(|&at| is_comment_content(&lines[at].content)))
        .collect();
    let bearing: Vec<usize> = block
        .iter()
        .copied()
        .filter(|&at| !line_free_text(&lines[at].content, at == 0).is_empty())
        .collect();

    // What each existing line becomes (`None`: deleted), and the new lines.
    let mut planned: Vec<Option<String>> = lines
        .iter()
        .map(|line| Some(line.content.clone()))
        .collect();
    let mut added: Vec<&str> = Vec::new();
    for j in 0..wanted.len().max(bearing.len()) {
        let want = wanted.get(j).map_or("", String::as_str);
        match bearing.get(j) {
            Some(&at) => planned[at] = with_free_text(&lines[at].content, want, at == 0),
            None if bearing.is_empty() && j == 0 => {
                planned[0] = with_free_text(&lines[0].content, want, true);
            }
            None => added.push(want),
        }
    }

    let indent = block
        .get(1)
        .or(lines.get(first_posting).map(|_| &first_posting))
        .map_or("    ", |&at| indent_of(&lines[at].content))
        .to_string();
    let last_block = block.last().copied().unwrap_or(0);
    let mut out: Vec<SpanLine> = Vec::with_capacity(lines.len() + added.len());
    let mut anchor = None;
    for (at, (line, content)) in lines.into_iter().zip(planned).enumerate() {
        if let Some(content) = content {
            out.push(SpanLine {
                content,
                end: line.end,
            });
        }
        if at == last_block {
            anchor = out.len().checked_sub(1);
        }
    }
    if let Some(anchor) = anchor {
        for (after, want) in (anchor..).zip(added) {
            insert_line_after(&mut out, after, format!("{indent}; {want}"), terminator);
        }
    }
    Ok(join_span(&out))
}

/// `content` (a posting line) with its same-line comment set to `want`
/// verbatim: the `;` and the spacing after it are kept, an empty `want`
/// drops the comment and the gap before it, and a line with no comment gains
/// `"  ; want"`.
fn with_same_line_comment(content: &str, want: &str) -> String {
    match content.find(';') {
        Some(semi) => {
            let body = &content[semi + 1..];
            if body.trim() == want {
                content.to_string()
            } else if want.is_empty() {
                content[..semi].trim_end().to_string()
            } else {
                let lead = &body[..body.len() - body.trim_start().len()];
                let lead = if body.trim().is_empty() { " " } else { lead };
                format!("{}{lead}{want}", &content[..=semi])
            }
        }
        None if want.is_empty() => content.to_string(),
        None => format!("{}  ; {want}", content.trim_end()),
    }
}

/// `content` (a `;` continuation line) reading `want` after its `;`: its
/// indentation and the spacing after the `;` are kept, and an empty `want`
/// leaves the bare `;`.
fn with_continuation_text(content: &str, want: &str) -> String {
    let semi = content.find(';').unwrap_or(content.len());
    let body = content.get(semi + 1..).unwrap_or_default();
    if body.trim() == want {
        return content.to_string();
    }
    let marker = content.get(..=semi).unwrap_or(";");
    if want.is_empty() {
        return marker.to_string();
    }
    let lead = &body[..body.len() - body.trim_start().len()];
    let lead = if lead.is_empty() { " " } else { lead };
    format!("{marker}{lead}{want}")
}

/// `text` with the `posting`-th posting's whole comment set to `wanted`
/// ([`EditOp::SetPostingComment`]): line 0 on the posting's own line, each
/// later one on the `;` lines under it, rewritten in place, added after the
/// last, or removed. A line that already reads as asked is not touched.
fn rewrite_posting_comment(
    text: &str,
    posting: usize,
    wanted: &[String],
    terminator: &str,
) -> Result<String, EditError> {
    let mut lines = span_lines(text);
    let at = posting_line_at(&lines, posting)?;
    let continuation: Vec<usize> = (at + 1..lines.len())
        .take_while(|&line| is_comment_content(&lines[line].content))
        .collect();
    lines[at].content = with_same_line_comment(
        &lines[at].content,
        wanted.first().map_or("", String::as_str),
    );

    let below = wanted.get(1..).unwrap_or_default();
    let indent = continuation
        .first()
        .map_or_else(
            || indent_of(&lines[at].content),
            |&line| indent_of(&lines[line].content),
        )
        .to_string();
    let mut removed: Vec<usize> = Vec::new();
    let mut added: Vec<&str> = Vec::new();
    for j in 0..continuation.len().max(below.len()) {
        match (continuation.get(j), below.get(j)) {
            (Some(&line), Some(want)) => {
                lines[line].content = with_continuation_text(&lines[line].content, want);
            }
            (Some(&line), None) => removed.push(line),
            (None, Some(want)) => added.push(want),
            (None, None) => {}
        }
    }
    let anchor = continuation.last().copied().unwrap_or(at);
    for (after, want) in (anchor..).zip(added) {
        let content = if want.is_empty() {
            format!("{indent};")
        } else {
            format!("{indent}; {want}")
        };
        insert_line_after(&mut lines, after, content, terminator);
    }
    for line in removed.into_iter().rev() {
        lines.remove(line);
    }
    Ok(join_span(&lines))
}

/// `text` with the `posting`-th posting's balance assertion removed: from the
/// end of its amount (or, on an elided leg, of its account) through the end
/// of the assertion. The amount, the comment and the gap before the comment
/// are kept. A posting with no assertion is left as it is.
fn rewrite_posting_assertion(text: &str, posting: usize) -> Result<String, EditError> {
    let mut lines = span_lines(text);
    let at = posting_line_at(&lines, posting)?;
    let content = lines[at].content.clone();
    let Some(asserts) = assertion_span(&content) else {
        return Ok(text.to_string());
    };
    let keep = content[..asserts.start].trim_end().len();
    lines[at].content = format!("{}{}", &content[..keep], &content[asserts.end..]);
    Ok(join_span(&lines))
}

/// How [`EditOp::SetAssertedQuantity`] writes its figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Figures {
    /// As the one there is written.
    AsThere,
    /// As a new amount is written.
    AsNew,
    /// The same with this decimal mark, for a file that reads the other as a
    /// thousands separator.
    Marked(char),
}

/// `text` with the figure the `posting`-th posting asserts replaced by
/// `amount`'s.
fn rewrite_asserted_quantity(
    text: &str,
    posting: usize,
    amount: &Amount,
    figures: Figures,
) -> Result<String, EditError> {
    let mut lines = span_lines(text);
    let at = posting_line_at(&lines, posting)?;
    let content = lines[at].content.clone();
    let asserts = assertion_span(&content).ok_or_else(|| {
        EditError::Unsupported("the posting asserts no balance on its line".to_string())
    })?;
    let written = &content[asserts.clone()];
    let sign = written.len() - written.trim_start_matches(['=', '*']).len();
    let (op, old) = written.split_at(sign);
    let new = match figures {
        Figures::AsThere => with_figure(old, amount),
        Figures::AsNew => None,
        Figures::Marked(mark) => Some(format!(" {}", render_amount(&marked(amount, mark)))),
    }
    .unwrap_or_else(|| format!(" {}", render_amount(amount)));
    lines[at].content = format!(
        "{}{op}{new}{}",
        &content[..asserts.start],
        &content[asserts.end..]
    );
    Ok(join_span(&lines))
}

/// `amount` and its cost with `mark` as their decimal mark.
fn marked(amount: &Amount, mark: char) -> Amount {
    let style = |style: &AmountStyle| AmountStyle {
        decimal_mark: Some(mark),
        ..style.clone()
    };
    Amount {
        style: style(&amount.style),
        cost: amount.cost.as_ref().map(|cost| {
            Box::new(crate::model::Cost {
                amount: marked(&cost.amount, mark),
                ..cost.as_ref().clone()
            })
        }),
        ..amount.clone()
    }
}

/// The amount written as `old` with `amount`'s quantity in place of its first
/// number, or `None` when that isn't one with plain digits.
fn with_figure(old: &str, amount: &Amount) -> Option<String> {
    let mut quoted = false;
    let mut sign = None;
    let start = old.char_indices().find_map(|(at, c)| {
        quoted ^= c == '"';
        if !quoted && matches!(c, '-' | '+') {
            sign = Some(at);
        }
        (!quoted && c.is_ascii_digit()).then_some(at)
    })?;
    let end = start + crate::parse::numeric_prefix_len(&old[start..]);
    let (before, figure, after) = (&old[..start], &old[start..end], &old[end..]);
    if figure.contains(['e', 'E']) || before.ends_with(['.', ',']) {
        return None;
    }

    let last = figure.rfind(|c: char| !c.is_ascii_digit());
    let last = last.and_then(|at| figure[at..].chars().next());
    let is_mark = last.is_some_and(|mark| {
        amount.style.decimal_mark == Some(mark) && figure.matches(mark).count() == 1
    });
    let (whole, group) = match last {
        Some(mark) if is_mark => {
            let whole = figure.split(mark).next()?;
            (whole, whole.chars().find(|c| !c.is_ascii_digit()))
        }
        group => (figure, group),
    };
    let mark = match last {
        Some(mark) if is_mark => mark,
        _ if group == Some('.') => ',',
        _ if group == Some(',') => '.',
        _ => amount.style.decimal_mark.unwrap_or('.'),
    };
    let decimals = if is_mark {
        figure.len() - whole.len() - 1
    } else {
        0
    };
    let exact = amount.quantity.normalized().places;
    let places = u32::try_from(decimals).ok()?.max(exact);
    let plain = render_dec(amount.quantity.rounded(places).ok()?, mark);
    let (negative, plain) = match plain.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, plain.as_str()),
    };
    let number = match group {
        Some(mark_between) => {
            let mut sizes: Vec<u8> = whole
                .rsplit(mark_between)
                .map(|digits| u8::try_from(digits.len()).ok())
                .collect::<Option<_>>()?;
            // The first can be short.
            sizes.pop();
            let groups = DigitGroups {
                mark: mark_between,
                sizes,
            };
            let number = grouped(plain, mark, &groups);
            // One alone could be read as the decimal mark, unless it can't be
            // one or the one there was read right.
            let could_be_decimal = matches!(mark_between, '.' | ',');
            let alone =
                |figure: &str| could_be_decimal && figure.matches(mark_between).count() == 1;
            if places == 0 && (is_mark || alone(&number) && !alone(figure)) {
                format!("{number}{mark}")
            } else {
                number
            }
        }
        // Too short to have shown how longer ones are written.
        None if whole.len() < 4 => match amount.style.digit_groups.as_deref() {
            Some(groups) if groups.mark != mark && places > 0 => grouped(plain, mark, groups),
            _ => plain.to_string(),
        },
        None => plain.to_string(),
    };
    // The sign goes where it was, else on the number.
    let signed = match (sign, negative) {
        (Some(at), true) => format!("{}-{}{number}", &before[..at], &before[at + 1..]),
        (Some(at), false) => format!("{}{}{number}", &before[..at], &before[at + 1..]),
        (None, true) => format!("{before}-{number}"),
        (None, false) => format!("{before}{number}"),
    };
    Some(format!("{signed}{after}"))
}

/// Where the posting on the line `content` asserts a balance: from the `=`
/// through the end of the amount.
fn assertion_span(content: &str) -> Option<std::ops::Range<usize>> {
    let (main, _) = split_comment(content);
    // Where the account ends, as the parser finds it: after the indentation
    // and any `*`/`!` marker, at the first run of two spaces or a tab. An `=`
    // inside the account name is not an assertion.
    let indent = indent_of(main).len();
    let rest = &main[indent..];
    let field = match rest.strip_prefix(['*', '!']) {
        Some(after) => indent + 1 + (after.len() - after.trim_start().len()),
        None => indent,
    };
    let amount_start = field + split_account_amount(&main[field..]).0.len();
    let eq = amount_start + main[amount_start..].find('=')?;
    Some(eq..main.trim_end().len())
}

/// What a posting-tag op does to the tag it names.
#[derive(Debug, Clone, Copy)]
enum PostingTagEdit<'a> {
    /// [`EditOp::SetPostingTag`]: one value (`Some`) or none at all.
    Set(Option<&'a str>),
    /// [`EditOp::AddPostingTagValue`].
    Add(&'a str),
    /// [`EditOp::RemovePostingTagValue`].
    Remove(&'a str),
}

impl PostingTagEdit<'_> {
    /// `tags` (a posting's own, in the model) as the op leaves them.
    fn apply_to(self, tags: &mut Vec<(String, String)>, name: &str) {
        match self {
            Self::Set(Some(value)) => match tags.iter().position(|(tag, _)| tag == name) {
                Some(first) => {
                    tags[first].1 = value.to_string();
                    let mut at = 0;
                    tags.retain(|(tag, _)| {
                        let keep = tag != name || at == first;
                        at += 1;
                        keep
                    });
                }
                None => tags.push((name.to_string(), value.to_string())),
            },
            Self::Set(None) => tags.retain(|(tag, _)| tag != name),
            Self::Add(value) => {
                if !tags.iter().any(|(tag, v)| tag == name && v == value) {
                    tags.push((name.to_string(), value.to_string()));
                }
            }
            Self::Remove(value) => tags.retain(|(tag, v)| !(tag == name && v == value)),
        }
    }
}

/// One posting-tag op: refuse what hledger could not read back, record what
/// the reparse must show in `expected`, and return `text` rewritten.
fn edit_posting_tag(
    expected: &mut Expected,
    txn: Tindex,
    text: &str,
    posting: usize,
    name: &str,
    edit: PostingTagEdit<'_>,
) -> Result<String, EditError> {
    let value = match edit {
        PostingTagEdit::Set(value) => value,
        PostingTagEdit::Add(value) | PostingTagEdit::Remove(value) => Some(value),
    };
    check_tag(name, value)?;
    let target = written_posting(&mut expected.model, txn, posting)?;
    edit.apply_to(&mut target.tags, name);
    let names = expected.tagged_postings.entry(posting).or_default();
    if !names.iter().any(|touched| touched == name) {
        names.push(name.to_string());
    }
    rewrite_posting_tag(text, posting, name, edit)
}

/// Every occurrence of the tag `name` in the comment of the posting on
/// `lines[at]` — its own line, then the `;` lines under it — as
/// `(line, comma segment, value)`, in file order.
fn posting_tag_occurrences(
    lines: &[SpanLine],
    at: usize,
    name: &str,
) -> Vec<(usize, usize, String)> {
    std::iter::once(at)
        .chain((at + 1..lines.len()).take_while(|&line| is_comment_content(&lines[line].content)))
        .filter_map(|line| {
            let content = &lines[line].content;
            content.find(';').map(|semi| (line, &content[semi + 1..]))
        })
        .flat_map(|(line, body)| {
            body.split(',')
                .enumerate()
                .filter_map(move |(segment, text)| {
                    tag_in_segment(text)
                        .filter(|(tag, _)| tag == name)
                        .map(|(_, value)| (line, segment, value))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `lines` with comma segment `segment` (a tag) of `lines[line]`'s
/// comment removed, with its separator. A posting line (`line == at`) left
/// with an empty comment drops its `;` and the gap before it; a `;` line left
/// empty goes whole.
fn remove_posting_tag_segment(lines: &mut Vec<SpanLine>, at: usize, line: usize, segment: usize) {
    let content = lines[line].content.clone();
    let Some(semi) = content.find(';') else {
        return;
    };
    let segments: Vec<&str> = content[semi + 1..].split(',').collect();
    let body = without_tag_segment(&segments, segment);
    if !body.trim().is_empty() {
        lines[line].content = format!("{}{body}", &content[..=semi]);
    } else if line == at {
        lines[line].content = content[..semi].trim_end().to_string();
    } else {
        lines.remove(line);
    }
}

/// `text` with the `posting`-th posting's tag `name` edited as `edit` says
/// (see [`JournalEditor::set_posting_tag`] and the two value ops). Only the
/// comma segments that change are touched; a new tag goes on the posting's
/// own line.
fn rewrite_posting_tag(
    text: &str,
    posting: usize,
    name: &str,
    edit: PostingTagEdit<'_>,
) -> Result<String, EditError> {
    let mut lines = span_lines(text);
    let at = posting_line_at(&lines, posting)?;
    let occurrences = posting_tag_occurrences(&lines, at, name);
    let append = |lines: &mut Vec<SpanLine>, value: &str| {
        let content = &lines[at].content;
        lines[at].content = match content.find(';') {
            Some(semi) => format!(
                "{}{}",
                &content[..=semi],
                appended_tag(&content[semi + 1..], name, value)
            ),
            None => format!("{}  ; {name}:{value}", content.trim_end()),
        };
    };
    // Each removal re-scans, since it shifts the segments (and maybe lines)
    // after it; every pass removes one occurrence, so this ends.
    let remove_while = |lines: &mut Vec<SpanLine>, skip: usize, doomed: &dyn Fn(&str) -> bool| {
        while let Some((line, segment, _)) = posting_tag_occurrences(lines, at, name)
            .into_iter()
            .skip(skip)
            .find(|(_, _, value)| doomed(value))
        {
            remove_posting_tag_segment(lines, at, line, segment);
        }
    };
    match edit {
        PostingTagEdit::Set(Some(value)) => match occurrences.first() {
            None => append(&mut lines, value),
            Some((line, segment, current)) => {
                if current != value {
                    let content = lines[*line].content.clone();
                    let semi = content.find(';').unwrap_or_default();
                    let segments: Vec<&str> = content[semi + 1..].split(',').collect();
                    lines[*line].content = format!(
                        "{}{}",
                        &content[..=semi],
                        with_tag_value(&segments, *segment, value)
                    );
                }
                remove_while(&mut lines, 1, &|_| true);
            }
        },
        PostingTagEdit::Set(None) => remove_while(&mut lines, 0, &|_| true),
        PostingTagEdit::Add(value) => {
            if !occurrences.iter().any(|(_, _, current)| current == value) {
                append(&mut lines, value);
            }
        }
        PostingTagEdit::Remove(value) => remove_while(&mut lines, 0, &|current| current == value),
    }
    Ok(join_span(&lines))
}

/// `comment` (the text after a `;`) with ` name:value` appended as its own
/// comma segment, whatever tags of that name it already holds.
fn appended_tag(comment: &str, name: &str, value: &str) -> String {
    if comment.trim().is_empty() {
        format!(" {name}:{value}")
    } else {
        format!("{}, {name}:{value}", comment.trim_end())
    }
}

/// `segments` (a comment split on `,`) rejoined with the tag in segment `at`
/// given `value`; the name, the spacing around the value and any free text
/// before the name stay.
fn with_tag_value(segments: &[&str], at: usize, value: &str) -> String {
    let segment = segments[at];
    // The caller found a tag here, so the segment has one.
    let colon = tag_name_span(segment).map_or(segment.len(), |name| name.end);
    let old = segment.get(colon + 1..).unwrap_or("");
    let (lead, trail) = if old.trim().is_empty() {
        (old, "")
    } else {
        (
            &old[..old.len() - old.trim_start().len()],
            &old[old.trim_end().len()..],
        )
    };
    let mut rebuilt: Vec<String> = segments.iter().map(|s| (*s).to_string()).collect();
    rebuilt[at] = format!("{}:{lead}{value}{trail}", &segment[..colon]);
    rebuilt.join(",")
}

/// `segments` (a comment split on `,`) rejoined without the tag in
/// segment `at`, and its separating comma. Free text that shared its segment
/// (`groceries reviewed:x`) stays.
pub(crate) fn without_tag_segment(segments: &[&str], at: usize) -> String {
    let segment = segments[at];
    let mut rebuilt: Vec<String> = segments.iter().map(|s| (*s).to_string()).collect();
    let prefix = tag_name_span(segment).map_or("", |name| &segment[..name.start]);
    if !prefix.trim().is_empty() {
        rebuilt[at] = prefix.trim_end().to_string();
    } else if segments.len() == 1 {
        return String::new();
    } else if at == 0 {
        let lead = &segment[..segment.len() - segment.trim_start().len()];
        rebuilt.remove(0);
        rebuilt[0] = format!("{lead}{}", rebuilt[0].trim_start());
    } else {
        rebuilt.remove(at);
        if at == segments.len() - 1 {
            return rebuilt.join(",").trim_end().to_string();
        }
    }
    rebuilt.join(",")
}

/// Set (`Some`) or remove (`None`) the tag `name` in one comment's text, by
/// hledger's rules: a comment is comma-separated segments, a segment is a tag
/// when it holds a `:`, the tag's name is the last word before that `:`, and
/// its value runs to the next comma.
///
/// `comment` is the text AFTER the `;` (its leading space included), and the
/// result is in the same form. Only the segment that changes is touched:
///
/// - **Set, present:** the first such tag's value is replaced; the name, the
///   spacing around the value, and any free text before the name stay.
/// - **Set, absent:** `, name:value` is appended (just ` name:value` when the
///   comment is empty).
/// - **Remove:** the first such tag goes with its separating comma. Free text
///   that shared its segment (`groceries reviewed:x`) stays.
///
/// ```
/// use ledgeline_core::edit::upsert_tag;
/// assert_eq!(upsert_tag(" groceries", "reviewed", Some("2026-10-30")),
///            " groceries, reviewed:2026-10-30");
/// assert_eq!(upsert_tag(" reviewed:2026-01-02, x:1", "reviewed", None), " x:1");
/// ```
#[must_use]
pub fn upsert_tag(comment: &str, name: &str, value: Option<&str>) -> String {
    let segments: Vec<&str> = comment.split(',').collect();
    match (tag_segment(&segments, name), value) {
        (Some(at), Some(value)) => with_tag_value(&segments, at, value),
        (Some(at), None) => without_tag_segment(&segments, at),
        (None, Some(value)) => appended_tag(comment, name, value),
        (None, None) => comment.to_string(),
    }
}

/// Render one amount exactly as a journal line writes it, with its lot
/// annotation in the notation it was read in, then its `@`/`@@`.
///
/// `pub` for [`crate::periodic`] and `ledgeline-server`'s `prices_api`, both of
/// which splice amounts into hand-assembled lines (a `~` rule, a `P` directive)
/// and must render them the same way a transaction edit does — two renderers
/// would eventually disagree about a decimal mark, and the difference would
/// land in someone's books.
///
/// A lot read from a lot SUBACCOUNT (`assets:broker:{2026-01-15, $50}`) is
/// written here as hledger's own annotation, since an amount on its own has no
/// account to carry it; [`format_transaction`] puts it back in the account.
///
/// The lot always comes before the `@`, as `hledger print` writes it: the
/// model does not record which came first, and hledger reads both orders the
/// same way.
pub fn render_amount(amount: &Amount) -> String {
    render_posting_amount(amount, false, Digits::Plain)
}

/// [`render_amount`], leaving out a lot the posting's account field already
/// writes ([`lot_subaccount_suffix`]).
fn render_posting_amount(amount: &Amount, lot_in_account: bool, digits: Digits) -> String {
    let mut rendered = render_number(&amount.commodity, amount.quantity, &amount.style, digits);
    if let Some(lot) = amount.lot.as_deref()
        && !lot_in_account
    {
        rendered.push(' ');
        rendered.push_str(&render_lot(lot));
    }
    // A cost inferred from the entry's amounts is not the file's to write.
    if let Some(cost) = amount.written_cost() {
        let op = match cost.kind {
            CostKind::Unit => " @ ",
            CostKind::Total => " @@ ",
        };
        rendered.push_str(op);
        // A `@@` total is stored normalized (`$135.00` as `135`, as hledger
        // does), so its written places come back from its style: padding
        // only, never rounding.
        let quantity = cost.amount.quantity;
        let quantity = if quantity.places < cost.amount.style.precision {
            quantity
                .rounded(cost.amount.style.precision)
                .unwrap_or(quantity)
        } else {
            quantity
        };
        rendered.push_str(&render_number(
            &cost.amount.commodity,
            quantity,
            &cost.amount.style,
            digits,
        ));
    }
    rendered
}

/// A lot annotation in the notation it was read in: hledger's
/// `{DATE, "LABEL", COST}` (also for a lot subaccount written on its own), or
/// Ledger's `{COST} [DATE] (LABEL)`.
fn render_lot(lot: &Lot) -> String {
    match lot.notation {
        LotNotation::Hledger | LotNotation::Subaccount => hledger_lot(lot),
        LotNotation::Ledger => {
            let mut out = lot.cost.as_ref().map(lot_cost_braces).unwrap_or_default();
            push_ledger_date_label(&mut out, lot);
            out
        }
    }
}

/// hledger's braces. `{{TOTAL}}` and `{=FIXED}` hold the cost alone, so a
/// date or label beside one (only a caller-built lot has both) is written
/// Ledger's way after them; hledger reads that as the same lot.
fn hledger_lot(lot: &Lot) -> String {
    match &lot.cost {
        Some(cost) if cost.kind == CostKind::Total || cost.fixed => {
            let mut out = lot_cost_braces(cost);
            push_ledger_date_label(&mut out, lot);
            out
        }
        cost => {
            let parts: Vec<String> = [
                lot.date.clone(),
                lot.label.as_ref().map(|label| format!("\"{label}\"")),
                cost.as_ref().map(render_lot_cost),
            ]
            .into_iter()
            .flatten()
            .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// `{COST}`, `{{TOTAL}}`, `{=COST}` or `{{=TOTAL}}`.
fn lot_cost_braces(cost: &LotCost) -> String {
    let fixed = if cost.fixed { "=" } else { "" };
    let body = render_lot_cost(cost);
    match cost.kind {
        CostKind::Unit => format!("{{{fixed}{body}}}"),
        CostKind::Total => format!("{{{{{fixed}{body}}}}}"),
    }
}

/// Ledger's ` [DATE]` and ` (LABEL)`, after whatever `out` holds.
fn push_ledger_date_label(out: &mut String, lot: &Lot) {
    let parts = [
        lot.date.as_ref().map(|date| format!("[{date}]")),
        lot.label.as_ref().map(|label| format!("({label})")),
    ];
    for part in parts.into_iter().flatten() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&part);
    }
}

/// A lot's cost as its literal was written: side, spacing, decimal mark and
/// digit groups ([`LotCost::basis_literal_style`]). hledger 2 reports that
/// literal style on `acostbasis`, so dropping a group mark here — as every
/// other amount's rendering does — would change what it prints.
fn render_lot_cost(cost: &LotCost) -> String {
    let literal = &cost.basis_literal_style;
    let mark = literal
        .decimal_mark
        .or(cost.amount.style.decimal_mark)
        .unwrap_or('.');
    let number = render_dec(cost.amount.quantity, mark);
    let number = match literal.digit_groups.as_deref() {
        Some(groups) => grouped(&number, mark, groups),
        None => number,
    };
    with_symbol(&cost.amount.commodity, number, literal)
}

/// `number` (as [`render_dec`] writes it) with its integer digits grouped.
fn grouped(number: &str, mark: char, groups: &DigitGroups) -> String {
    let (sign, unsigned) = match number.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", number),
    };
    let (int, frac) = match unsigned.split_once(mark) {
        Some((int, frac)) => (int, Some(frac)),
        None => (unsigned, None),
    };
    let int = crate::display::group_digits(int, groups);
    match frac {
        Some(frac) => format!("{sign}{int}{mark}{frac}"),
        None => format!("{sign}{int}"),
    }
}

/// The posting's lot written as a lot subaccount (`:{2026-01-15, $50}`),
/// when that is how it was read and it is still one: a date and a unit cost,
/// which is all hledger 2 accepts in an account name.
fn lot_subaccount_suffix(posting: &Posting) -> Option<String> {
    match posting.amounts.as_slice() {
        [amount] => amount
            .lot
            .as_deref()
            .filter(|lot| {
                lot.notation == LotNotation::Subaccount
                    && lot.date.is_some()
                    && lot
                        .cost
                        .as_ref()
                        .is_some_and(|cost| cost.kind == CostKind::Unit && !cost.fixed)
            })
            .map(|lot| format!(":{}", hledger_lot(lot))),
        _ => None,
    }
}

fn render_assertion(assertion: &BalanceAssertion, digits: Digits) -> String {
    let op = match (assertion.total, assertion.inclusive) {
        (true, true) => "==*",
        (true, false) => "==",
        (false, true) => "=*",
        (false, false) => "=",
    };
    // The whole amount: hledger keeps a cost (or lot) on an asserted amount
    // (`= 10 AAA @ $5.00`, reported on `baamount`), so a re-render keeps it.
    format!(
        "  {op} {}",
        render_posting_amount(&assertion.amount, false, digits)
    )
}

/// Render `commodity` + `quantity` per `style`'s side/spacing/decimal-mark.
/// Digit grouping is intentionally omitted.
/// A symbol hledger can only read quoted (one with a space, a digit or an
/// operator character, such as `"ACME Index Fund"`) is written quoted; the
/// parser keeps the name without its quotes.
/// A commodity symbol as a journal must write it: bare when every character
/// may appear in a bare symbol, else double-quoted (`"PEPE24478"`, `"AB 1"`) —
/// hledger rejects a bare symbol with a digit or space in it.
#[must_use]
pub fn render_commodity(symbol: &str) -> std::borrow::Cow<'_, str> {
    if symbol.chars().all(crate::parse::is_commodity_char) {
        std::borrow::Cow::Borrowed(symbol)
    } else {
        std::borrow::Cow::Owned(format!("\"{symbol}\""))
    }
}

fn render_priced(commodity: &Commodity, quantity: Dec, style: &AmountStyle) -> String {
    let number = render_dec(quantity, style.decimal_mark.unwrap_or('.'));
    with_symbol(commodity, number, style)
}

/// [`render_priced`], or with `style`'s digit groups for [`Digits::Grouped`].
fn render_number(
    commodity: &Commodity,
    quantity: Dec,
    style: &AmountStyle,
    digits: Digits,
) -> String {
    let groups = match (digits, style.digit_groups.as_deref()) {
        (Digits::Grouped, Some(groups)) => groups,
        _ => return render_priced(commodity, quantity, style),
    };
    let mark = style.decimal_mark.unwrap_or('.');
    if groups.mark == mark {
        // A group mark that is also the decimal mark can't be read back.
        return render_priced(commodity, quantity, style);
    }
    let plain = render_dec(quantity, mark);
    let mut number = grouped(&plain, mark, groups);
    if quantity.places == 0 && number.len() > plain.len() {
        number.push(mark);
    }
    with_symbol(commodity, number, style)
}

/// `number` with `commodity`'s symbol on `style`'s side and spacing.
fn with_symbol(commodity: &Commodity, number: String, style: &AmountStyle) -> String {
    if commodity.0.is_empty() {
        return number;
    }
    let symbol = render_commodity(&commodity.0);
    match (style.side, style.spaced) {
        (CommoditySide::Left, false) => format!("{symbol}{number}"),
        (CommoditySide::Left, true) => format!("{symbol} {number}"),
        (CommoditySide::Right, false) => format!("{number}{symbol}"),
        (CommoditySide::Right, true) => format!("{number} {symbol}"),
    }
}

/// The widest fractional precision [`render_dec`] will lay out.
///
/// Re-exported from [`crate::decimal`] rather than restated: this file and
/// `assertions.rs` each carried their own `255`, and `convert::ofx` carried none
/// at all, which is how the OFX diagnostic renderer ended up able to allocate a
/// gigabyte from a 400-byte statement.
use crate::decimal::MAX_RENDER_PLACES;

/// Render a [`Dec`] using `mark` as the decimal separator, exactly (no rounding,
/// no grouping): `Dec::new(180_000, 2)` → `1800.00`, `Dec::new(5, 3)` → `0.005`.
///
/// # Total by construction
/// `Dec::places` is a `u32` but Rust's format width is a `u16`, so the obvious
/// `format!("{digits:0>width$}", width = places + 1)` panics with *"Formatting
/// argument out of range"* once `places >= 65535`. Since [`format_transaction`]
/// returns a `String` and cannot signal failure, this function must be total.
/// Two changes make it so:
///
/// - the zero padding is built with [`str::repeat`], which takes no width
///   argument and so has no such limit;
/// - `places` is clamped to [`MAX_RENDER_PLACES`], bounding the output to a few
///   hundred bytes rather than the ~64 KB single amount line a `places = 65534`
///   request would otherwise commit to the user's books.
///
/// A clamped render is a *different number* from the one passed in, and it is
/// never silently written: it differs from the input by at least a factor of ten,
/// so the reparse-and-compare guard in [`JournalEditor::add_transaction`] /
/// [`JournalEditor::replace_transaction`] rejects it with
/// [`EditError::RoundTripMismatch`]. Validating `places` at the wire boundary
/// remains the primary fix; this is the backstop that keeps the core from
/// panicking or allocating unboundedly if that boundary is ever bypassed.
#[must_use]
pub fn render_dec(value: Dec, mark: char) -> String {
    let negative = value.mantissa < 0;
    let digits = value.mantissa.unsigned_abs().to_string();
    let places = value.places.min(MAX_RENDER_PLACES) as usize;
    let body = if places == 0 {
        digits
    } else {
        // Ensure there is at least one integer digit before the mark.
        let padded = match (places + 1).checked_sub(digits.len()) {
            Some(zeros) if zeros > 0 => "0".repeat(zeros) + &digits,
            _ => digits,
        };
        // `padded.len() > places` holds in both branches, so this cannot wrap,
        // and every byte is ASCII, so the split is on a char boundary.
        let split = padded.len() - places;
        format!("{}{mark}{}", &padded[..split], &padded[split..])
    };
    if negative { format!("-{body}") } else { body }
}

// ---------------------------------------------------------------------------
// Post-edit verification (DL-4)
// ---------------------------------------------------------------------------

/// One transaction's identity for the before/after comparison: the file it lives
/// in, and its exact source text.
type TxnSource<'a> = (&'a Path, &'a str);

/// Whether two readings of a journal give every entry, rule and declaration the
/// same account names, and say the same otherwise.
fn same_reading(before: &Journal, after: &Journal) -> bool {
    fn postings(postings: &[crate::model::Posting]) -> Vec<(&str, &str)> {
        postings
            .iter()
            .map(|posting| (posting.account.0.as_str(), posting.comment.as_str()))
            .collect()
    }
    let transactions = |journal: &Journal| -> Vec<_> {
        let said = journal.transactions.iter().map(|txn| {
            (
                txn.date.clone(),
                txn.description.clone(),
                txn.comment.clone(),
                txn.postings.len(),
            )
        });
        said.collect()
    };
    let names = |journal: &Journal| -> Vec<String> {
        let declared = journal.accounts.iter().map(|decl| decl.name.0.clone());
        declared.collect()
    };
    let same_postings =
        |a: &[crate::model::Posting], b: &[crate::model::Posting]| postings(a) == postings(b);
    transactions(before) == transactions(after)
        && names(before) == names(after)
        && before
            .transactions
            .iter()
            .zip(&after.transactions)
            .all(|(a, b)| same_postings(&a.postings, &b.postings))
        && before.periodic_transactions.len() == after.periodic_transactions.len()
        && before
            .periodic_transactions
            .iter()
            .zip(&after.periodic_transactions)
            .all(|(a, b)| same_postings(&a.postings, &b.postings))
        && before.auto_rules.len() == after.auto_rules.len()
        && before
            .auto_rules
            .iter()
            .zip(&after.auto_rules)
            .all(|(a, b)| a.raw == b.raw && a.postings == b.postings)
}

/// Every transaction's exact source text, in journal order, read out of `texts`
/// (resolved absolute path → whole file contents) using the LF-only line
/// numbering the parser assigned.
///
/// Each file is split into lines ONCE: pulling every transaction's span by
/// rescanning its file from the top would be quadratic in a large journal, and
/// this runs on every edit.
///
/// An entry made from CSV data has no text here, only its file: no edit can
/// change it, and a reparse makes it from the same conversion.
///
/// Borrowed, not copied: a transaction's lines are contiguous in its file, so
/// its text is one slice. Copying every transaction's text (and path) of a
/// 200k journal twice per edit was a quarter of a bulk insert.
fn transaction_sources<'a>(
    journal: &'a Journal,
    text_of: &dyn Fn(&Path) -> Option<&'a str>,
) -> Result<Vec<TxnSource<'a>>, EditError> {
    // Per file: its text and the byte offset each line starts at (LF-only,
    // as `split_inclusive('\n')` numbers them), plus the end.
    let mut by_file: HashMap<&PathBuf, (&'a str, Vec<usize>)> = HashMap::new();
    for txn in &journal.transactions {
        if !by_file.contains_key(&txn.source_file) {
            // Every file a transaction came from is loaded by `load`, so a miss
            // means the edit introduced a source we have no buffer for. Refusing
            // is the safe direction: the guard cannot vouch for what it cannot read.
            let text = if journal.is_from_csv(txn) {
                ""
            } else {
                text_of(&txn.source_file).ok_or_else(|| {
                    EditError::Internal(format!(
                        "no loaded text for source file {}",
                        txn.source_file.display()
                    ))
                })?
            };
            let starts: Vec<usize> = std::iter::once(0)
                .chain(text.match_indices('\n').map(|(at, _)| at + 1))
                .filter(|&at| at < text.len())
                .chain(std::iter::once(text.len()))
                .collect();
            by_file.insert(&txn.source_file, (text, starts));
        }
    }
    Ok(journal
        .transactions
        .iter()
        .map(|txn| {
            let (text, starts) = by_file
                .get(&txn.source_file)
                .map_or(("", &[0][..]), |(text, starts)| (*text, starts.as_slice()));
            // `starts` has one entry per line plus the end, so `lines` is
            // `starts.len() - 1`, as `split_inclusive` would count them.
            let lines = starts.len() - 1;
            let from = (txn.source_span.0.line.saturating_sub(1) as usize).min(lines);
            let to = (txn.source_span.1.line.saturating_sub(1) as usize).clamp(from, lines);
            (txn.source_file.as_path(), &text[starts[from]..starts[to]])
        })
        .collect())
}

/// A transaction's file and text, line terminator aside: what a reorder keeps.
fn same_text<'a>((file, text): &TxnSource<'a>) -> (&'a Path, &'a str) {
    (*file, strip_terminator(text))
}

/// `sources` as an order-free set (each transaction's file and text, line
/// terminator aside), for [`JournalEditor::sort_sources`]'s "only the order
/// changed" check.
fn same_set<'a>(sources: &[TxnSource<'a>]) -> Vec<(&'a Path, &'a str)> {
    let mut set: Vec<_> = sources.iter().map(same_text).collect();
    set.sort_unstable();
    set
}

/// Require that AT MOST ONE transaction differs between the before and after
/// states: the two sequences must agree on a common prefix and a common suffix,
/// leaving no more than one transaction between them on either side.
///
/// That is the shape of every operation here — a delete removes one, an add
/// inserts one, an in-place edit rewrites one — so anything wider means the edit
/// reached a transaction it was never asked to touch. Aligning by prefix and
/// suffix rather than by index is what makes this work across the renumbering an
/// insert or delete causes.
///
/// Comparing the text with its final line terminator removed is the one
/// deliberate tolerance: appending to a file that does not end in a newline
/// legitimately gives the last transaction the terminator it lacked. Every other
/// byte must match.
fn check_single_change(before: &[TxnSource<'_>], after: &[TxnSource<'_>]) -> Result<(), EditError> {
    let same = |a: &TxnSource<'_>, b: &TxnSource<'_>| {
        a.0 == b.0 && strip_terminator(a.1) == strip_terminator(b.1)
    };
    let prefix = before
        .iter()
        .zip(after)
        .take_while(|(a, b)| same(a, b))
        .count();
    let overlap = before.len().min(after.len()) - prefix;
    let suffix = (1..=overlap)
        .take_while(|k| same(&before[before.len() - k], &after[after.len() - k]))
        .count();

    let changed_before = before.len() - prefix - suffix;
    let changed_after = after.len() - prefix - suffix;
    if changed_before <= 1 && changed_after <= 1 {
        return Ok(());
    }
    Err(EditError::Internal(format!(
        "the edit rewrote {changed_before} transaction(s) into {changed_after}; \
         only the addressed transaction may change"
    )))
}

/// Reject an edit that leaves any transaction unbalanced which was not already
/// unbalanced before it.
///
/// Diffing against the before state rather than demanding a wholly balanced
/// journal is the point: a journal that already contains an unbalanced
/// transaction has to stay editable, or one bad row anywhere freezes the entire
/// file — including the edit that would fix it.
fn check_no_new_imbalance(
    before_journal: &Journal,
    before: &[TxnSource<'_>],
    after_journal: &Journal,
    after: &[TxnSource<'_>],
) -> Result<(), EditError> {
    // The AFTER state first: when it is clean (the usual case) nothing can be
    // new, and the before state need not be checked at all — a whole-journal
    // balance pass saved per edit. Every other outcome is decided exactly as
    // before.
    let introduced = imbalance_keys(after_journal, after);
    if matches!(&introduced, Ok(keys) if keys.is_empty()) {
        return Ok(());
    }
    // If the journal could not be balance-checked BEFORE the edit — an
    // arithmetic overflow summing an amount too wide for `i128` — then this edit
    // is not what broke it, and refusing would leave the user unable to make the
    // very edit that would. The byte-identity guard above still stands.
    let Ok(mut existing) = imbalance_keys(before_journal, before) else {
        return Ok(());
    };
    // Reaching here means the edit itself introduced an unsummable amount:
    // refuse it, as unbalanced-or-unprovable.
    let introduced = introduced.map_err(|_| EditError::Unbalanced(Imbalance::default()))?;
    for (key, imbalance) in introduced {
        match existing.iter().position(|(known, _)| *known == key) {
            Some(at) => {
                existing.swap_remove(at);
            }
            // `Unbalanced` rather than a new variant: the server matches
            // `EditError` exhaustively, and this is precisely what it means.
            None => return Err(EditError::Unbalanced(imbalance)),
        }
    }
    Ok(())
}

/// One key per unbalanced transaction — file, balancing group, and exact source
/// text. Keying on the text rather than the index is what survives the
/// renumbering an insert or delete causes, so a pre-existing failure is still
/// recognised as the same one afterwards.
///
/// Each key comes with what that transaction is off by, for the message.
fn imbalance_keys(
    journal: &Journal,
    sources: &[TxnSource<'_>],
) -> Result<Vec<(String, Imbalance)>, EditError> {
    // Balanced as every read balances it: an entry whose equity conversion
    // postings stand for a cost is not off by that cost.
    check_transaction_balances(&crate::lots::conversions_balanced(journal))?
        .into_iter()
        .map(|failure| {
            let (file, text) = sources.get(failure.transaction_index).ok_or_else(|| {
                EditError::Internal("a balance failure named an unknown transaction".into())
            })?;
            let key = format!(
                "{}\u{0}{:?}\u{0}{}",
                file.display(),
                failure.group,
                strip_terminator(text)
            );
            let imbalance = Imbalance {
                date: Some(failure.transaction_date.clone()),
                residual: failure.residual.iter().map(render_amount).collect(),
                elided: 0,
            };
            Ok((key, imbalance))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Balance + round-trip validation
// ---------------------------------------------------------------------------

/// Whether a set of postings balances.
///
/// Real and balanced-virtual postings balance within their own groups; virtual
/// (`(a)`) postings are excluded. A group with exactly one amount-less posting
/// balances by construction (that leg is inferred on re-parse); two or more
/// amount-less postings in a group cannot be inferred and do not balance. A
/// group where every posting has an amount balances iff every commodity's
/// cost-adjusted total is zero.
fn is_balanced(postings: &[Posting]) -> Result<bool, DecError> {
    Ok(imbalance(postings)?.is_none())
}

/// [`is_balanced`], saying what is off when the postings don't balance: the
/// group's elided postings when there are several, else each commodity's
/// non-zero sum (in the style of the first amount that contributed to it).
///
/// An amountless posting with a balance assertion is a balance ASSIGNMENT
/// ([`crate::assignments`]): it is not an elided leg, and its amount depends on
/// the running balance, so a group holding one is not summed here — whether it
/// balances is the reparsed journal's to say ([`check_transaction_balances`]).
fn imbalance(postings: &[Posting]) -> Result<Option<Imbalance>, DecError> {
    let assignment = |p: &Posting| p.amounts.is_empty() && p.balance_assertion.is_some();
    for ptype in [PostingType::Regular, PostingType::BalancedVirtual] {
        let group: Vec<&Posting> = postings.iter().filter(|p| p.ptype == ptype).collect();
        let elided = group
            .iter()
            .filter(|p| p.amounts.is_empty() && !assignment(p))
            .count();
        if elided > 1 {
            return Ok(Some(Imbalance {
                elided,
                ..Imbalance::default()
            }));
        }
        if elided == 1 || group.iter().any(|p| assignment(p)) {
            continue;
        }
        let residual = group_residual(&group, crate::parse::cost_value)?;
        // hledger 2 also accepts a sale written with its basis and its price
        // whose gain is written out: it balances at the basis (as the parser
        // checks it).
        // Real disposal classification replaces this.
        let sells_at_basis = group.iter().flat_map(|p| &p.amounts).any(|amount| {
            amount.cost.is_some() && amount.lot.is_some() && amount.quantity.mantissa < 0
        });
        if !residual.is_empty()
            && !(sells_at_basis && group_residual(&group, crate::parse::basis_value)?.is_empty())
        {
            return Ok(Some(Imbalance {
                residual,
                ..Imbalance::default()
            }));
        }
    }
    Ok(None)
}

/// How a balance check values one amount, as the parser's: at cost
/// ([`crate::parse::cost_value`]) or, for a sale written out at its basis,
/// at the basis ([`crate::parse::basis_value`]).
type Valuation = fn(&Amount) -> Result<(&Commodity, Dec, &AmountStyle), DecError>;

/// Each commodity's non-zero sum over `group`, valued by `value`, rendered in
/// the style of the first amount that contributed to it. A posting whose cost
/// equity conversion postings stand for ([`crate::model::LotMarks::cost_posting`])
/// counts in its own commodity, as the parser's balance check counts it.
fn group_residual(group: &[&Posting], value: Valuation) -> Result<Vec<String>, DecError> {
    let mut sums: Vec<(&Commodity, Dec, &AmountStyle)> = Vec::new();
    let amounts = group.iter().flat_map(|posting| {
        let cost_posting = posting.lot_marks.cost_posting;
        posting
            .amounts
            .iter()
            .map(move |amount| (cost_posting, amount))
    });
    for (cost_posting, amount) in amounts {
        let (commodity, quantity, style) = if cost_posting {
            (&amount.commodity, amount.quantity, &amount.style)
        } else {
            value(amount)?
        };
        match sums.iter_mut().find(|(c, _, _)| *c == commodity) {
            Some((_, total, _)) => *total = total.add(quantity)?,
            None => sums.push((commodity, quantity, style)),
        }
    }
    Ok(sums
        .iter()
        .filter(|(_, total, _)| !total.is_zero())
        .map(|(commodity, total, style)| render_priced(commodity, *total, style))
        .collect())
}

/// [`EditError::Unbalanced`], saying by how much, unless `postings` balance.
fn require_balanced(postings: &[Posting]) -> Result<(), EditError> {
    match imbalance(postings)? {
        Some(imbalance) => Err(EditError::Unbalanced(imbalance)),
        None => Ok(()),
    }
}

/// [`require_balanced`] for `txn` as an entry of `journal`: when equity
/// conversion postings stand for a posting's cost, that cost is left out, as
/// every read balances the entry ([`crate::lots::conversion_balanced_postings`]),
/// so an exchange hledger reads as balanced can be written.
fn require_balanced_in(journal: &Journal, txn: &Transaction) -> Result<(), EditError> {
    match crate::lots::conversion_balanced_postings(journal, txn) {
        Some(postings) => require_balanced(&postings),
        None => require_balanced(&txn.postings),
    }
}

/// Refuse an edit that leaves a transaction hledger would refuse to read, in a
/// way the journal didn't already hold: an account name with an empty part, a
/// code that is never closed ([`FindingKind::Strict`]).
///
/// Ledgeline reads these and only flags them, so without this an edit could
/// write a journal hledger can't open. What the journal already has stays
/// editable, compared by what is wrong (the message names the account or text).
fn check_no_new_strict_finding(before: &Journal, after: &Journal) -> Result<(), EditError> {
    let strict = |journal: &'_ Journal| {
        journal
            .findings
            .iter()
            .filter(|finding| finding.kind == FindingKind::Strict && finding.transaction.is_some())
            .map(|finding| finding.message.clone())
            .collect::<Vec<_>>()
    };
    let known: HashSet<String> = strict(before).into_iter().collect();
    match strict(after)
        .into_iter()
        .find(|message| !known.contains(message))
    {
        Some(message) => Err(EditError::Unsupported(message)),
        None => Ok(()),
    }
}

/// Whether a re-parsed transaction is semantically the one we intended to add:
/// same header fields and comment and, for each posting, the same account,
/// posting TYPE, dates, comment, balance ASSERTION and (for explicit postings)
/// the same amount values and costs. An elided input posting (empty `amounts`) skips the amount check — its
/// value is inferred on re-parse.
///
/// # The two fields this used to wave through (DL-2)
/// A balance assertion was never compared at all, so a formatter or wire model
/// that dropped `= $99.00` produced a transaction this function called
/// equivalent — and the user's reconciliation anchor was gone for good. Posting
/// type is compared (and always has been), but note what that can and cannot
/// catch: it compares the caller's INTENT against the reparse, so it catches the
/// formatter turning `[budget:env]` into `budget:env`; it cannot catch a request
/// model that never carried the brackets in the first place, because by then
/// `Regular` *is* the intent. That half has to be fixed at the wire boundary.
#[cfg(test)]
fn transactions_equivalent(input: &Transaction, parsed: &Transaction) -> bool {
    transaction_difference(input, parsed).is_none()
}

/// The first difference between what an edit meant (`input`) and what the
/// journal read back (`parsed`), or `None` when they are equivalent.
fn transaction_difference(input: &Transaction, parsed: &Transaction) -> Option<Box<Mismatch>> {
    header_difference(input, parsed)
        .or_else(|| comment_difference(None, &input.comment, &parsed.comment))
        .or_else(|| posting_count_difference(input, parsed))
        .or_else(|| {
            input
                .postings
                .iter()
                .zip(&parsed.postings)
                .enumerate()
                .find_map(|(at, (a, b))| {
                    Mismatch::of(
                        Some(at),
                        "account",
                        a.account.0.as_str(),
                        b.account.0.as_str(),
                        quoted,
                    )
                    .or_else(|| Mismatch::of(Some(at), "type", &a.ptype, &b.ptype, debug))
                    .or_else(|| comment_difference(Some(at), &a.comment, &b.comment))
                    // A date nobody asked for came from the comment's text.
                    .or_else(|| Mismatch::of(Some(at), "date", &a.date, &b.date, debug))
                    .or_else(|| Mismatch::of(Some(at), "secondary date", &a.date2, &b.date2, debug))
                    .or_else(|| assertion_difference(at, a, b))
                    .or_else(|| {
                        Mismatch::unless(
                            a.amounts.is_empty() || amounts_equivalent(&a.amounts, &b.amounts),
                            Some(at),
                            "amount",
                            a.amounts.as_slice(),
                            b.amounts.as_slice(),
                            amounts_text,
                        )
                    })
                })
        })
}

/// The first header field (date, secondary date, status, code, description)
/// `parsed` reads differently from `want`.
fn header_difference(want: &Transaction, parsed: &Transaction) -> Option<Box<Mismatch>> {
    Mismatch::of(
        None,
        "date",
        want.date.as_str(),
        parsed.date.as_str(),
        quoted,
    )
    .or_else(|| Mismatch::of(None, "secondary date", &want.date2, &parsed.date2, debug))
    .or_else(|| Mismatch::of(None, "status", &want.status, &parsed.status, debug))
    .or_else(|| Mismatch::of(None, "code", &want.code, &parsed.code, debug))
    .or_else(|| {
        Mismatch::of(
            None,
            "description",
            want.description.as_str(),
            parsed.description.as_str(),
            quoted,
        )
    })
}

/// The transaction's or the `at`-th posting's comment, when it reads back
/// differently, line for line.
fn comment_difference(at: Option<usize>, want: &str, got: &str) -> Option<Box<Mismatch>> {
    let lines = |comment| comment_lines(comment).collect::<Vec<_>>();
    Mismatch::of(at, "comment", &lines(want), &lines(got), debug)
}

fn posting_count_difference(want: &Transaction, parsed: &Transaction) -> Option<Box<Mismatch>> {
    Mismatch::of(
        None,
        "number of postings",
        &want.postings.len(),
        &parsed.postings.len(),
        usize::to_string,
    )
}

fn assertion_difference(at: usize, want: &Posting, got: &Posting) -> Option<Box<Mismatch>> {
    let (want, got) = (
        want.balance_assertion.as_ref(),
        got.balance_assertion.as_ref(),
    );
    Mismatch::unless(
        assertions_equivalent(want, got),
        Some(at),
        "balance assertion",
        &want,
        &got,
        |assertion| assertion.map_or_else(|| "none".to_string(), |a| render_amount(&a.amount)),
    )
}

/// A [`Mismatch`] shows text quoted…
fn quoted(text: &str) -> String {
    format!("\"{text}\"")
}

/// …and other fields as Rust prints them.
fn debug<T: std::fmt::Debug>(value: &T) -> String {
    format!("{value:?}")
}

/// Amounts as the journal would write them; `nothing` for none.
fn amounts_text(amounts: &[Amount]) -> String {
    if amounts.is_empty() {
        "nothing".to_string()
    } else {
        amounts
            .iter()
            .map(render_amount)
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

/// Whether a re-parsed balance assertion preserves the intended one: same
/// presence, same `=`/`==`/`=*` flavour, and the same asserted amount by value.
///
/// `position` is deliberately excluded — the input's is whatever the caller
/// happened to build, while the parsed one records where the `=` actually landed
/// in the file, so they differ on every successful edit.
fn assertions_equivalent(
    input: Option<&BalanceAssertion>,
    parsed: Option<&BalanceAssertion>,
) -> bool {
    match (input, parsed) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.inclusive == b.inclusive
                && a.total == b.total
                && amount_value_equivalent(&a.amount, &b.amount)
        }
        _ => false,
    }
}

fn amounts_equivalent(input: &[Amount], parsed: &[Amount]) -> bool {
    input.len() == parsed.len()
        && input
            .iter()
            .zip(parsed)
            .all(|(x, y)| amount_value_equivalent(x, y) && costs_equivalent(x, y))
}

/// Whether a re-parsed amount preserves the intended commodity **and value** —
/// the round-trip guard's core comparison, deliberately tolerant of resolutions
/// the parser performs legitimately while still catching real corruption.
///
/// - **Quantity** is compared by numeric VALUE. [`Dec`] equality already ignores
///   scale (`-50` equals `-50.00`), so a value formatted as a bare number and
///   re-parsed at a `D`-directive's precision does not trip the guard — whereas a
///   decimal-mark corruption (e.g. `1234.50` becoming `123450`) is a genuinely
///   different value and is still rejected.
/// - **Commodity** must match exactly, UNLESS the input commodity is EMPTY. A
///   blank commodity formats as a bare number that the parser legitimately
///   resolves from a `D` directive (or literal inference), so the resolved
///   commodity is accepted. A non-empty input commodity is still matched
///   strictly, so a corrupted symbol is caught.
fn amount_value_equivalent(input: &Amount, parsed: &Amount) -> bool {
    let commodity_ok = input.commodity.0.is_empty() || input.commodity == parsed.commodity;
    commodity_ok && input.quantity == parsed.quantity
}

fn costs_equivalent(input: &Amount, parsed: &Amount) -> bool {
    let costs = match (&input.cost, &parsed.cost) {
        (None, None) => true,
        (Some(a), Some(b)) => a.kind == b.kind && amount_value_equivalent(&a.amount, &b.amount),
        _ => false,
    };
    costs && lots_equivalent(input.lot.as_deref(), parsed.lot.as_deref())
}

/// Whether a re-parsed lot annotation is the intended one: the same date,
/// label and cost (unit or total, fixed or not, same commodity and value) —
/// or no lot on either side. A lot appearing from nowhere is a mismatch too:
/// an account name ending in `:{…}` would otherwise turn into a lot unseen.
///
/// The notation is not compared: it is spelling, and hledger reads every
/// spelling the same way. The writers keep it anyway ([`render_lot`]).
fn lots_equivalent(input: Option<&Lot>, parsed: Option<&Lot>) -> bool {
    match (input, parsed) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.date == b.date
                && a.label == b.label
                && match (&a.cost, &b.cost) {
                    (None, None) => true,
                    (Some(x), Some(y)) => {
                        x.kind == y.kind
                            && x.fixed == y.fixed
                            && amount_value_equivalent(&x.amount, &y.amount)
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

/// `new` (a full or partial re-render) with each lot of `old` put back where
/// the caller rebuilt the posting without one: the same position, the same
/// commodity, and no lot of its own. `None` when there is nothing to restore.
///
/// The edit wire carries no lot yet, so a client that
/// re-saves a lot posting sends it back plain, with the per-unit cost hledger
/// 2 derives from the lot (`acost`) as if it were an `@`. Written as sent,
/// `10 AAPL {$50}` would become `10 AAPL @ $50` — a plain conversion, which
/// hledger 2 reads differently. So the lot comes back, and a cost that is
/// exactly that derived one is dropped again; a cost the file wrote itself
/// (`-5 AAPL {$50} @ $70`) is kept as sent.
///
/// Positions only pair up when the counts agree; otherwise nothing is
/// restored and [`refuse_lot_loss`] decides.
fn restore_lots(old: &[&Posting], new: &[Posting]) -> Option<Vec<Posting>> {
    if old.len() != new.len() {
        return None;
    }
    let mut restored: Option<Vec<Posting>> = None;
    for (at, (was, now)) in old.iter().zip(new).enumerate() {
        let [was_amount] = was.amounts.as_slice() else {
            continue;
        };
        let [now_amount] = now.amounts.as_slice() else {
            continue;
        };
        if let Some(amount) = restored_lot(was_amount, now_amount) {
            restored.get_or_insert_with(|| new.to_vec())[at].amounts = vec![amount];
        }
    }
    restored
}

/// `now` with `was`'s lot, when `was` had one and `now` names the same
/// commodity without one (see [`restore_lots`]).
fn restored_lot(was: &Amount, now: &Amount) -> Option<Amount> {
    let lot = was.lot.as_ref()?;
    if now.lot.is_some() || now.commodity != was.commodity {
        return None;
    }
    let derived = was.cost.is_none()
        && match (now.cost.as_deref(), was.effective_cost()) {
            (Some(sent), Some(derived)) => {
                sent.kind == derived.kind
                    && sent.amount.commodity == derived.amount.commodity
                    && sent.amount.quantity == derived.amount.quantity
            }
            _ => false,
        };
    Some(Amount {
        lot: Some(lot.clone()),
        cost: if derived { None } else { now.cost.clone() },
        ..now.clone()
    })
}

/// Refuse a re-render that would write a lot posting of `old` as a plain
/// amount: `new` has a posting on the same account, in the same commodity,
/// with no lot. That is the silent downgrade (`{$50}` to `@ $50`, or to
/// nothing) hledger 2 reads as a different transaction. Removing the posting,
/// or moving it to another account, is a visible change and is allowed; so is
/// a lot that changed, which the caller wrote on purpose.
fn refuse_lot_loss(old: &[&Posting], new: &[Posting]) -> Result<(), EditError> {
    let lost = old.iter().enumerate().find_map(|(at, was)| {
        let lot = was.amounts.iter().find(|amount| amount.lot.is_some())?;
        new.iter()
            .any(|now| {
                now.account == was.account
                    && now
                        .amounts
                        .iter()
                        .any(|amount| amount.lot.is_none() && amount.commodity == lot.commodity)
            })
            .then_some((at, lot))
    });
    match lost {
        Some((at, lot)) => Err(EditError::Unsupported(format!(
            "posting {} holds the lot {}, and this edit would write it without one; edit lots \
             in the journal file",
            at + 1,
            render_amount(lot)
        ))),
        None => Ok(()),
    }
}

/// The postings of `txn` its file writes: not those an `=` rule generated.
fn written_postings(txn: &Transaction) -> Vec<&Posting> {
    txn.postings
        .iter()
        .filter(|posting| posting.generated.is_none())
        .collect()
}

// ---------------------------------------------------------------------------
// Atomic write
// ---------------------------------------------------------------------------

/// Write `bytes` to `path` atomically — temp file in the same directory,
/// `fsync`, `rename` — expecting nothing about what is there now beyond "a
/// regular file, or nothing". For files the app owns outright (prefs, recents,
/// sidecars) and for a CSV destination the caller has just vetted.
///
/// **A symlink at `path` is refused, never followed.** Writes to a user's books
/// go through [`crate::pinned::replace`] with a [`crate::pinned::Pin`] instead,
/// which also refuses a file that is no longer the one that was read; see
/// [`crate::pinned`] for the whole argument, including what the rename does and
/// does not carry forward. A target that does not exist yet is created `0600`.
///
/// # Errors
/// Any I/O error; the original file is untouched and no temp file is left.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    crate::pinned::replace(path, bytes, &crate::pinned::Pin::none())
        .map(|_| ())
        .map_err(std::io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountName, Cost, SourcePos};
    use crate::parse::parse_journal;

    fn dollar_style() -> AmountStyle {
        AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: 2,
        }
    }

    fn eur_style() -> AmountStyle {
        AmountStyle {
            side: CommoditySide::Right,
            spaced: true,
            decimal_mark: Some(','),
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

    fn posting(account: &str, amounts: Vec<Amount>) -> Posting {
        Posting {
            account_as_written: None,
            status: Status::Unmarked,
            ptype: PostingType::Regular,
            account: AccountName(account.into()),
            amounts,
            balance_assertion: None,
            date: None,
            date2: None,
            comment: String::new(),
            tags: vec![],
            generated: None,
            elided: false,
            lot: None,
            lot_marks: crate::model::LotMarks::default(),
        }
    }

    fn txn(date: &str, description: &str, postings: Vec<Posting>) -> Transaction {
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
            source_span: (
                SourcePos { line: 1, column: 1 },
                SourcePos { line: 3, column: 1 },
            ),
            source_file: PathBuf::new(),
        }
    }

    #[test]
    fn render_dec_shapes() {
        assert_eq!(render_dec(Dec::new(180_000, 2), '.'), "1800.00");
        assert_eq!(render_dec(Dec::new(5, 3), '.'), "0.005");
        assert_eq!(render_dec(Dec::new(-165_891, 2), '.'), "-1658.91");
        assert_eq!(render_dec(Dec::new(1000, 0), '.'), "1000");
        assert_eq!(render_dec(Dec::new(64500, 2), ','), "645,00");
        assert_eq!(render_dec(Dec::new(0, 0), '.'), "0");
    }

    /// SEC-2 item 4: `render_dec` must be total. Rust's format width is a `u16`,
    /// so the old `format!("{digits:0>width$}")` panicked with "Formatting
    /// argument out of range" once `places >= 65535` — reachable straight from
    /// the edit wire, where it returned no HTTP response at all.
    #[test]
    fn render_dec_is_total_for_extreme_places() {
        let expected = |places: u32| {
            let places = places.min(MAX_RENDER_PLACES) as usize;
            if places == 0 {
                "5".to_string()
            } else {
                format!("0.{}5", "0".repeat(places - 1))
            }
        };

        for places in [
            0,
            1,
            10,
            MAX_RENDER_PLACES - 1,
            MAX_RENDER_PLACES,
            MAX_RENDER_PLACES + 1,
            65_534, // the last value the old code survived
            65_535, // the first value the old code panicked on
            u32::MAX,
        ] {
            let rendered = render_dec(Dec::new(5, places), '.');
            assert_eq!(rendered, expected(places), "at places = {places}");
            assert!(
                rendered.len() <= MAX_RENDER_PLACES as usize + 2,
                "output must stay bounded at places = {places}, got {} bytes",
                rendered.len()
            );
        }
    }

    /// The widest mantissa at the widest scale: no panic, no unbounded string,
    /// and `i128::MIN` still negates safely via `unsigned_abs`.
    #[test]
    fn render_dec_handles_the_extreme_mantissa() {
        let rendered = render_dec(Dec::new(i128::MIN, u32::MAX), '.');
        assert!(rendered.starts_with("-0."));
        // sign + leading zero + mark + MAX_RENDER_PLACES fractional digits.
        assert_eq!(rendered.len(), MAX_RENDER_PLACES as usize + 3);
        assert!(rendered.ends_with(&i128::MIN.unsigned_abs().to_string()));
    }

    #[test]
    fn format_simple_cleared_txn_with_elided_leg() {
        let formatted = format_transaction(&txn(
            "2026-07-01",
            "Landlord | rent",
            vec![
                posting("expenses:housing:rent", vec![dollars(180_000, 2)]),
                posting("assets:bank:checking", vec![]),
            ],
        ));
        assert_eq!(
            formatted,
            "2026-07-01 * Landlord | rent\n    \
             expenses:housing:rent  $1800.00\n    assets:bank:checking\n"
        );
    }

    #[test]
    fn format_reparses_to_equivalent_transaction() {
        // A cost + comma-decimal EUR + code + comment all round-trip.
        let mut t = txn(
            "2025-09-12",
            "Hotel Adlon | lodging",
            vec![
                posting(
                    "expenses:travel:lodging",
                    vec![Amount {
                        commodity_as_written: None,
                        commodity: Commodity("EUR".into()),
                        quantity: Dec::new(64500, 2),
                        style: eur_style(),
                        cost: None,
                        lot: None,
                    }],
                ),
                posting("assets:bank:wise:eur", vec![]),
            ],
        );
        t.code = "INV-9".into();
        t.comment = "trip: berlin\n".into();

        let text = format_transaction(&t);
        // Declare EUR's comma-decimal style so the reparse reads it correctly.
        let journal_text = format!("commodity 1.000,00 EUR\n\n{text}");
        let journal = parse_journal(&journal_text, "t.journal").unwrap();
        let parsed = &journal.transactions[0];
        assert!(transactions_equivalent(&t, parsed), "got: {text}");
        assert_eq!(parsed.code, "INV-9");
        assert_eq!(parsed.postings[0].amounts[0].quantity, Dec::new(64500, 2));
    }

    #[test]
    fn format_unit_cost_and_status_and_assertion() {
        let mut buy = txn(
            "2024-09-16",
            "Fidelity | buy AAPL",
            vec![
                posting(
                    "assets:broker:taxable:aapl",
                    vec![Amount {
                        commodity_as_written: None,
                        commodity: Commodity("AAPL".into()),
                        quantity: Dec::new(10, 0),
                        style: AmountStyle {
                            side: CommoditySide::Right,
                            spaced: true,
                            decimal_mark: Some('.'),
                            digit_groups: None,
                            precision: 0,
                        },
                        cost: Some(Box::new(Cost {
                            kind: CostKind::Unit,
                            amount: dollars(22000, 2),
                            inferred: false,
                        })),
                        lot: None,
                    }],
                ),
                posting("assets:broker:taxable:cash", vec![]),
            ],
        );
        // posting-level status + balance assertion on the first posting.
        buy.postings[0].status = Status::Cleared;
        buy.postings[0].balance_assertion = Some(BalanceAssertion {
            amount: dollars(500_000, 2),
            inclusive: false,
            total: false,
            position: SourcePos { line: 2, column: 1 },
        });

        let text = format_transaction(&buy);
        assert!(text.contains("* assets:broker:taxable:aapl  10 AAPL @ $220.00  = $5000.00"));
        // Re-parses cleanly and balances.
        let journal = parse_journal(&text, "t.journal").unwrap();
        assert!(is_balanced(&journal.transactions[0].postings).unwrap());
    }

    #[test]
    fn is_balanced_detects_imbalance() {
        // Two explicit legs that do not sum to zero.
        let unbalanced = vec![
            posting("a", vec![dollars(100, 0)]),
            posting("b", vec![dollars(-99, 0)]),
        ];
        assert!(!is_balanced(&unbalanced).unwrap());

        // Same legs, now balanced.
        let balanced = vec![
            posting("a", vec![dollars(100, 0)]),
            posting("b", vec![dollars(-100, 0)]),
        ];
        assert!(is_balanced(&balanced).unwrap());

        // Two elided legs cannot be inferred.
        let two_elided = vec![posting("a", vec![]), posting("b", vec![])];
        assert!(!is_balanced(&two_elided).unwrap());
    }

    #[test]
    fn unit_cost_balances_in_cost_commodity() {
        let postings = vec![
            posting(
                "assets:broker:aapl",
                vec![Amount {
                    commodity_as_written: None,
                    commodity: Commodity("AAPL".into()),
                    quantity: Dec::new(10, 0),
                    style: dollar_style(),
                    cost: Some(Box::new(Cost {
                        kind: CostKind::Unit,
                        amount: dollars(22000, 2),
                        inferred: false,
                    })),
                    lot: None,
                }],
            ),
            posting("assets:broker:cash", vec![dollars(-220_000, 2)]),
        ];
        assert!(is_balanced(&postings).unwrap());
    }

    #[test]
    fn add_with_empty_commodity_resolves_via_d_directive() {
        // A `D` default-commodity directive is in effect; the new transaction's
        // explicit leg carries an EMPTY commodity, which `format_transaction`
        // renders as a bare number and the parser resolves to `$`. The round-trip
        // guard must accept the resolved commodity and the value (scale-tolerant),
        // rather than tripping `RoundTripMismatch`.
        let text =
            "D $1,000.00\n\n2026-07-01 * X\n    expenses:a  $50.00\n    assets:bank:checking\n";
        let mut editor = JournalEditor::from_text("/tmp/d.journal", text).unwrap();

        let new_txn = txn(
            "2026-07-03",
            "t",
            vec![
                posting(
                    "assets:bank:checking",
                    vec![Amount {
                        commodity_as_written: None,
                        commodity: Commodity(String::new()),
                        quantity: Dec::new(-50, 0),
                        style: dollar_style(),
                        cost: None,
                        lot: None,
                    }],
                ),
                posting("expenses:food", vec![]),
            ],
        );

        editor
            .add_transaction(&new_txn, InsertPosition::Append)
            .expect("empty-commodity add should resolve via the D directive");

        // The value lands on disk as a bare number under the `D` directive...
        assert!(
            editor.text().contains("assets:bank:checking  -50"),
            "got:\n{}",
            editor.text()
        );
        // ...and reads back with the RESOLVED commodity (`$`) and intended value.
        let added = editor
            .journal()
            .transactions
            .iter()
            .find(|t| t.description == "t")
            .expect("added transaction present after reparse");
        let checking = added
            .postings
            .iter()
            .find(|p| p.account.0 == "assets:bank:checking")
            .expect("checking posting present");
        assert_eq!(checking.amounts[0].commodity, Commodity("$".into()));
        assert_eq!(checking.amounts[0].quantity, Dec::new(-50, 0));
    }

    #[test]
    fn round_trip_guard_tolerates_scale_but_catches_corruption() {
        // Same value at a different scale (a `D`-directive precision): -50 vs
        // -50.00, same commodity — accepted (value equality ignores scale).
        let intended = txn(
            "2026-07-03",
            "t",
            vec![
                posting("a", vec![dollars(-50, 0)]),
                posting("b", vec![dollars(50, 0)]),
            ],
        );
        let rescaled = txn(
            "2026-07-03",
            "t",
            vec![
                posting("a", vec![dollars(-5000, 2)]),
                posting("b", vec![dollars(5000, 2)]),
            ],
        );
        assert!(transactions_equivalent(&intended, &rescaled));

        // A decimal-mark corruption turning 1234.50 into 123450 is a DIFFERENT
        // value and is still rejected.
        let good = txn(
            "2026-07-03",
            "t",
            vec![posting("a", vec![dollars(123_450, 2)])],
        );
        let corrupted = txn(
            "2026-07-03",
            "t",
            vec![posting("a", vec![dollars(123_450, 0)])],
        );
        assert!(!transactions_equivalent(&good, &corrupted));

        // A non-empty commodity that reparses to a DIFFERENT symbol is still
        // rejected — strict commodity match is preserved for explicit commodities.
        let usd = txn("2026-07-03", "t", vec![posting("a", vec![dollars(50, 0)])]);
        let eur = txn(
            "2026-07-03",
            "t",
            vec![posting(
                "a",
                vec![Amount {
                    commodity_as_written: None,
                    commodity: Commodity("EUR".into()),
                    quantity: Dec::new(50, 0),
                    style: eur_style(),
                    cost: None,
                    lot: None,
                }],
            )],
        );
        assert!(!transactions_equivalent(&usd, &eur));
    }

    #[test]
    fn fingerprint_components_are_the_documented_fnv1a_64_and_length() {
        // Published FNV-1a 64 test vectors: a host recomputing the hash outside
        // Rust (the iOS coordinator) is checked against the same numbers.
        let empty = Fingerprint::of_bytes(b"");
        assert_eq!(empty.content_hash(), 0xcbf2_9ce4_8422_2325);
        assert_eq!(empty.content_len(), 0);
        assert_eq!(
            Fingerprint::of_bytes(b"a").content_hash(),
            0xaf63_dc4c_8601_ec8c
        );
        let foobar = Fingerprint::of_bytes(b"foobar");
        assert_eq!(foobar.content_hash(), 0x8594_4171_f739_67e8);
        assert_eq!(foobar.content_len(), 6);
    }

    #[test]
    fn fingerprint_content_authoritative() {
        let a = Fingerprint::of_bytes(b"hello world\n");
        let b = Fingerprint::of_bytes(b"hello world\n");
        let c = Fingerprint::of_bytes(b"hello wor1d\n");
        assert!(a.content_matches(&b)); // identical content
        assert!(!a.content_matches(&c)); // content differs
    }

    /// DL-1: the line index must agree with `str::lines()`, not with ropey's
    /// Unicode line breaks, for every character the two disagree on.
    #[test]
    fn line_index_is_lf_only() {
        for break_char in [
            '\u{000B}', '\u{000C}', '\r', '\u{0085}', '\u{2028}', '\u{2029}',
        ] {
            let text = format!("a{break_char}b\nc\n");
            let rope = Rope::from_str(&text);
            let lines = Lines::new(&rope);
            assert_eq!(
                lines.len(),
                text.lines().count() + 1,
                "{break_char:?}: one line per `\\n`, plus the phantom final line"
            );
            assert_eq!(lines.line_to_char(0).unwrap(), 0);
            // Line 1 starts after the ONLY real break, the `\n` at index 3.
            assert_eq!(lines.line_to_char(1).unwrap(), 4, "{break_char:?}");
            assert_eq!(lines.char_to_line(2).unwrap(), 0, "{break_char:?}");
            assert_eq!(lines.char_to_line(4).unwrap(), 1, "{break_char:?}");
        }
    }

    /// `line_to_char` accepts one past the end (a transaction ending at EOF),
    /// and the empty buffer has exactly one line.
    #[test]
    fn line_index_edges() {
        let empty = Rope::from_str("");
        assert_eq!(Lines::new(&empty).len(), 1);
        assert_eq!(Lines::new(&empty).line_to_char(0).unwrap(), 0);

        let rope = Rope::from_str("a\nb\n");
        let lines = Lines::new(&rope);
        assert_eq!(lines.len(), 3, "a trailing newline yields a phantom line");
        assert_eq!(lines.line_to_char(3).unwrap(), 4, "one past the end is EOF");
        assert!(lines.line_to_char(4).is_err());

        let unterminated = Rope::from_str("a\nb");
        let lines = Lines::new(&unterminated);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines.line_to_char(2).unwrap(), 3);
    }

    fn sources<'a>(texts: &[&'a str]) -> Vec<TxnSource<'a>> {
        texts.iter().map(|t| (Path::new("/j"), *t)).collect()
    }

    /// DL-4: the shapes every operation legitimately produces are accepted, and
    /// the shape DL-1's corruption produced is not.
    #[test]
    fn single_change_guard_accepts_only_one_edited_transaction() {
        let before = sources(&["A\n", "B\n", "C\n"]);

        // Delete the middle: one before, none after.
        assert!(check_single_change(&before, &sources(&["A\n", "C\n"])).is_ok());
        // Insert in the middle: none before, one after.
        assert!(check_single_change(&before, &sources(&["A\n", "X\n", "B\n", "C\n"])).is_ok());
        // Rewrite one in place.
        assert!(check_single_change(&before, &sources(&["A\n", "B2\n", "C\n"])).is_ok());
        // A no-op is trivially fine.
        assert!(check_single_change(&before, &before).is_ok());
        // A last transaction that gains the newline it lacked at EOF.
        assert!(check_single_change(&sources(&["A\n", "C"]), &sources(&["A\n", "C\n"])).is_ok());

        // The DL-1 shape: deleting B also destroyed a posting of A. The count
        // check saw 3 -> 2 and was satisfied; this must not be.
        let corrupted = sources(&["A-mutilated\n", "C\n"]);
        assert!(
            check_single_change(&before, &corrupted).is_err(),
            "a delete that also rewrote a neighbour must be rejected"
        );
        // Two transactions rewritten at once.
        assert!(check_single_change(&before, &sources(&["A2\n", "B2\n", "C\n"])).is_err());
    }

    /// DL-2's guard half: a dropped or altered balance assertion must fail the
    /// round-trip comparison.
    #[test]
    fn a_figure_is_written_like_the_one_before_it() {
        let style = |decimal_mark, groups: Option<char>| AmountStyle {
            side: CommoditySide::Left,
            spaced: false,
            decimal_mark: Some(decimal_mark),
            digit_groups: groups.map(|mark| {
                Arc::new(DigitGroups {
                    mark,
                    sizes: vec![3],
                })
            }),
            precision: 2,
        };
        let (us, eu) = (style('.', Some(',')), style(',', Some('.')));
        let plain = style('.', None);
        for (old, style, quantity, new) in [
            (" $1,110,945.00", &us, "1110940", " $1,110,940.00"),
            (" $ 1110945.00", &us, "1110940", " $ 1110940.00"),
            // Too short to say, so as the books do.
            (" $999.00", &us, "1005", " $1,005.00"),
            (" $999.00", &plain, "1005", " $1005.00"),
            (" $999", &us, "1005", " $1005"),
            (" $1,000.00", &us, "95.5", " $95.50"),
            (" $5", &plain, "5.25", " $5.25"),
            // Two marks are plain, and one alone is not.
            (" 1,110,945 JPY", &plain, "999999", " 999,999. JPY"),
            (" 1,110,945 JPY", &plain, "2110940", " 2,110,940 JPY"),
            (" $1,000.", &us, "2000", " $2,000."),
            (" 1.234,50 EUR", &eu, "2234.5", " 2.234,50 EUR"),
            (
                " 1 234,50 EUR",
                &style(',', None),
                "2234.5",
                " 2 234,50 EUR",
            ),
            (" 12,34,567.00 INR", &us, "2234567", " 22,34,567.00 INR"),
            (" $-5.00", &us, "-7", " $-7.00"),
            (" -$5.00", &us, "7", " $7.00"),
            (" -$5.00", &us, "-7", " -$7.00"),
            (" $5.00", &us, "-7", " $-7.00"),
            (" \"A-1 X\" 5.00", &us, "-7", " \"A-1 X\" -7.00"),
            (" 10 AAA @ $5.00", &us, "12", " 12 AAA @ $5.00"),
            // Every mark the parser reads between digits.
            (" 1'000.00 CHF", &plain, "987.5", " 987.50 CHF"),
            (" 1'000.00 CHF", &plain, "2000", " 2'000.00 CHF"),
            (" 1'000 CHF", &plain, "2000", " 2'000 CHF"),
            (" 1_000.00 CHF", &plain, "2000", " 2_000.00 CHF"),
            (" 1\u{a0}000.00 CHF", &plain, "2000", " 2\u{a0}000.00 CHF"),
        ] {
            let amount = Amount {
                commodity: Commodity("$".to_string()),
                quantity: Dec::parse(quantity, '.').expect("a number"),
                style: style.clone(),
                cost: None,
                lot: None,
                commodity_as_written: None,
            };
            assert_eq!(with_figure(old, &amount).as_deref(), Some(new), "{old}");
        }
    }

    #[test]
    fn round_trip_guard_compares_balance_assertions() {
        let with_assertion = |assertion: Option<BalanceAssertion>| {
            let mut t = txn(
                "2026-07-03",
                "t",
                vec![
                    posting("assets:cash", vec![dollars(-50, 0)]),
                    posting("expenses:x", vec![dollars(50, 0)]),
                ],
            );
            t.postings[0].balance_assertion = assertion;
            t
        };
        let assertion = |mantissa: i128, total: bool, inclusive: bool| {
            Some(BalanceAssertion {
                amount: dollars(mantissa, 2),
                inclusive,
                total,
                position: SourcePos { line: 2, column: 1 },
            })
        };

        let intended = with_assertion(assertion(9900, false, false));
        // Dropped entirely — the DL-2 loss.
        assert!(!transactions_equivalent(&intended, &with_assertion(None)));
        // A different asserted amount.
        assert!(!transactions_equivalent(
            &intended,
            &with_assertion(assertion(9800, false, false))
        ));
        // `=` silently promoted to `==`.
        assert!(!transactions_equivalent(
            &intended,
            &with_assertion(assertion(9900, true, false))
        ));
        // `=` silently promoted to `=*`.
        assert!(!transactions_equivalent(
            &intended,
            &with_assertion(assertion(9900, false, true))
        ));
        // Preserved, at a different scale and a different source position: fine.
        let mut same = with_assertion(assertion(990_000, false, false));
        same.postings[0]
            .balance_assertion
            .as_mut()
            .expect("assertion")
            .amount
            .quantity = Dec::new(9900, 2);
        same.postings[0]
            .balance_assertion
            .as_mut()
            .expect("assertion")
            .position = SourcePos {
            line: 99,
            column: 7,
        };
        assert!(transactions_equivalent(&intended, &same));
    }

    /// DL-6: the header rebuild keeps the user's own date token.
    #[test]
    fn header_rebuild_preserves_the_original_date_token() {
        let mut t = txn("2026-01-01", "Payee", vec![]);
        t.code = "42".into();
        t.status = Status::Pending;

        let rope = Rope::from_str("2026/01/01 * (42) Payee\n");
        let lines = Lines::new(&rope);
        assert_eq!(
            rebuild_header(&t, &lines, 0).unwrap(),
            "2026/01/01 ! (42) Payee"
        );

        // An ISO original is left exactly as `format_header` renders it.
        let rope = Rope::from_str("2026-01-01 * (42) Payee\n");
        let lines = Lines::new(&rope);
        assert_eq!(
            rebuild_header(&t, &lines, 0).unwrap(),
            "2026-01-01 ! (42) Payee"
        );
    }

    /// The byte walk counts terminators exactly as the char walk did.
    #[test]
    fn dominant_terminator_reads_bytes_as_it_read_chars() {
        let mut runner = proptest::test_runner::TestRunner::default();
        runner
            .run(&"[a\\r\\né€\\n]{0,64}", |text| {
                let rope = Rope::from_str(&text);
                proptest::prop_assert_eq!(
                    dominant_terminator(&rope),
                    dominant_terminator_by_chars(&rope)
                );
                proptest::prop_assert_eq!(
                    dominant_line_terminator(text.as_bytes()),
                    dominant_terminator_by_chars(&rope)
                );
                Ok(())
            })
            .expect("agrees");
    }

    /// DL-6: the terminator actually in use wins, and a tie favours `\n`.
    #[test]
    fn dominant_terminator_follows_the_file() {
        assert_eq!(dominant_terminator(&Rope::from_str("a\nb\n")), "\n");
        assert_eq!(dominant_terminator(&Rope::from_str("a\r\nb\r\n")), "\r\n");
        assert_eq!(dominant_terminator(&Rope::from_str("")), "\n");
        // Mixed, LF in the majority.
        assert_eq!(dominant_terminator(&Rope::from_str("a\r\nb\nc\n")), "\n");
    }

    // -----------------------------------------------------------------------
    // Bulk add (perf fix): exactly ONE whole-journal reparse per batch,
    // regardless of the batch size.
    //
    // This is the strong, deterministic proof the root cause is actually
    // fixed — a wall-clock timing test (see `tests/edit.rs`) can be fooled by
    // machine speed either direction; a call counter cannot. See
    // `BULK_REPARSE_COUNT`'s own docs for why this lives here rather than in
    // the integration tests (which cannot see a `#[cfg(test)]` item of this
    // crate).
    // -----------------------------------------------------------------------

    #[test]
    fn add_transactions_reparses_the_whole_journal_exactly_once_regardless_of_batch_size() {
        BULK_REPARSE_COUNT.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut editor = JournalEditor::from_text(
            "mem.journal",
            "2020-01-01 * seed\n    expenses:a  $1.00\n    assets:bank\n",
        )
        .unwrap();

        // 500 new transactions, all landing in the same gap (the only existing
        // transaction is the 2020 seed) — the worst case for the grouping /
        // chaining logic, and exactly the shape of a real QuickBooks import.
        let batch: Vec<Transaction> = (0..500)
            .map(|i| {
                let date = format!("2024-{:02}-{:02}", (i % 12) + 1, (i % 28) + 1);
                txn(
                    &date,
                    &format!("bulk {i}"),
                    vec![
                        posting("expenses:bulk", vec![dollars(100 + i128::from(i), 2)]),
                        posting("assets:bank", vec![]),
                    ],
                )
            })
            .collect();

        editor
            .add_transactions(&batch, InsertPosition::DateOrdered)
            .expect("a large, well-formed batch must add cleanly");

        assert_eq!(editor.transaction_count(), 501);
        assert_eq!(
            BULK_REPARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "the whole-journal reparse must run exactly once for the whole batch, not once per \
             transaction"
        );
        // The journal that was actually written still parses and balances.
        assert!(JournalEditor::from_text("x.journal", &editor.text()).is_ok());
    }

    #[test]
    fn add_transactions_bad_batch_member_does_not_reparse_at_all() {
        BULK_REPARSE_COUNT.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut editor = JournalEditor::from_text(
            "mem.journal",
            "2020-01-01 * seed\n    expenses:a  $1.00\n    assets:bank\n",
        )
        .unwrap();
        let good = txn(
            "2024-01-01",
            "good",
            vec![
                posting("expenses:bulk", vec![dollars(500, 2)]),
                posting("assets:bank", vec![]),
            ],
        );
        // Two explicit legs that do not balance and no elided leg to absorb it.
        let bad = txn(
            "2024-01-02",
            "bad",
            vec![
                posting("expenses:bulk", vec![dollars(500, 2)]),
                posting("assets:bank", vec![dollars(-400, 2)]),
            ],
        );
        let before = editor.text();

        let err = editor
            .add_transactions(&[good, bad], InsertPosition::Append)
            .unwrap_err();
        assert!(matches!(err, EditError::BulkTransaction { index: 1, .. }));
        // Caught by the cheap, all-N-first structural pass — no reparse needed.
        assert_eq!(
            BULK_REPARSE_COUNT.load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        assert_eq!(editor.text(), before);
    }

    /// The batch's whole point: ONE whole-journal reparse for
    /// the batch, however many transactions it edits — and none at all for a
    /// batch refused before anything is rewritten. Counted through the
    /// per-thread [`REPARSES`] hook, which parallel tests cannot disturb.
    #[test]
    fn apply_batch_reparses_the_whole_journal_exactly_once() {
        let text: String = (0..60)
            .map(|n| {
                format!(
                    "2026-01-{:02} Cafe {n}\n    expenses:unknown  $1.00\n    assets:cash\n\n",
                    1 + n % 28
                )
            })
            .collect();
        let mut editor = JournalEditor::from_text("mem.journal", &text).unwrap();
        let edits: Vec<(Tindex, Fingerprint, Vec<EditOp>)> = (1..=50)
            .map(|n| {
                let index = Tindex(n);
                let ops = vec![
                    EditOp::SetPostingAccount {
                        posting: 0,
                        account: "expenses:coffee".to_string(),
                    },
                    EditOp::SetTxnTag {
                        name: "reviewed".to_string(),
                        value: Some("2026-10-30".to_string()),
                    },
                ];
                (index, editor.transaction_fingerprint(index).unwrap(), ops)
            })
            .collect();

        REPARSES.with(|count| count.set(0));
        editor
            .apply_batch(&edits)
            .expect("a well-formed batch applies");
        assert_eq!(REPARSES.with(std::cell::Cell::get), 1);
        assert_eq!(editor.text().matches("reviewed:2026-10-30").count(), 50);

        // A stale fingerprint is refused before any rope is rewritten.
        let stale = vec![(Tindex(55), edits[0].1.clone(), edits[0].2.clone())];
        REPARSES.with(|count| count.set(0));
        assert!(editor.apply_batch(&stale).is_err());
        assert_eq!(REPARSES.with(std::cell::Cell::get), 0);
    }

    /// Taking many out is one edit as well, and leaves what taking them out one
    /// at a time does.
    #[test]
    fn delete_transactions_reparses_the_whole_journal_exactly_once() {
        let text: String = (0..60)
            .map(|n| {
                format!(
                    "; about {n}\n2026-01-{:02} Cafe {n}\n    expenses:unknown  $1.00\n    \
                     assets:cash\n\n",
                    1 + n % 28
                )
            })
            .collect();
        for gone in [
            (1..=60).step_by(3).collect::<Vec<u32>>(),
            vec![7, 8, 9, 59, 60],
            vec![60, 1],
            (1..=60).collect(),
        ] {
            let open = || JournalEditor::from_text("mem.journal", text.trim_end()).expect("opens");
            let gone: Vec<Tindex> = gone.into_iter().map(Tindex).collect();
            let mut at_once = open();
            REPARSES.with(|count| count.set(0));
            at_once.delete_transactions(&gone).expect("they go");
            assert_eq!(REPARSES.with(std::cell::Cell::get), 1);

            let mut each = open();
            let mut last_first = gone.clone();
            last_first.sort_by_key(|index| std::cmp::Reverse(index.0));
            for index in last_first {
                each.delete_transaction(index).expect("it goes");
            }
            assert_eq!(at_once.text(), each.text(), "{gone:?}");
        }
        let mut editor = JournalEditor::from_text("mem.journal", &text).expect("opens");
        let missing = editor.delete_transactions(&[Tindex(1), Tindex(99)]);
        assert!(matches!(missing, Err(EditError::TransactionNotFound(99))));
        assert_eq!(editor.text(), text);
    }

    /// An exchange written with equity conversion postings for its cost. hledger
    /// 2 reads it as balanced: the two conversion postings stand for the
    /// `@ $1.35`, so that cost is left out (checked on hledger 2.0.99,
    /// 2026-12-20).
    const EXCHANGE: &str = "\
2026-02-01 Exchange
    assets:euros               €100 @ $1.35
    equity:conversion:$-€:€   €-100
    equity:conversion:$-€:$    $135
    assets:dollars            $-135
";

    /// The editor balances such an entry as every read does, so it can be
    /// edited in place, replaced (alone or in a batch) and added.
    #[test]
    fn an_exchange_with_conversion_postings_can_be_edited() {
        let open = || JournalEditor::from_text("mem.journal", EXCHANGE).expect("opens");

        let mut editor = open();
        editor
            .set_txn_comment(Tindex(1), "checked")
            .expect("a comment edit");
        assert!(editor.text().contains("; checked"), "{}", editor.text());

        let mut editor = open();
        let txn = editor.journal().transactions[0].clone();
        editor
            .replace_transaction(Tindex(1), &txn)
            .expect("replaced as it is");

        let mut editor = open();
        let fingerprint = editor.transaction_fingerprint(Tindex(1)).expect("found");
        editor
            .apply_batch(&[(
                Tindex(1),
                fingerprint,
                vec![EditOp::Replace(Box::new(txn.clone()))],
            )])
            .expect("replaced in a batch");

        let mut editor = open();
        let copy = Transaction {
            date: "2026-02-02".into(),
            ..txn
        };
        editor
            .add_transaction(&copy, InsertPosition::Append)
            .expect("a copy added");
        assert_eq!(editor.journal().transactions.len(), 2);

        // With the last leg left for hledger to fill: it takes `$-135`.
        let mut editor = open();
        let mut blank = copy.clone();
        blank.postings[3].amounts.clear();
        editor
            .add_transaction(&blank, InsertPosition::Append)
            .expect("added with a blank leg");
        assert!(
            editor.text().ends_with("    assets:dollars\n"),
            "{}",
            editor.text()
        );
    }

    /// An exchange that is off is still refused, as hledger refuses it.
    #[test]
    fn an_exchange_that_is_off_is_still_refused() {
        let mut editor = JournalEditor::from_text("mem.journal", EXCHANGE).expect("opens");
        let mut txn = editor.journal().transactions[0].clone();
        txn.postings[3].amounts[0].quantity = Dec::new(-13_000, 2);
        let refused = editor.replace_transaction(Tindex(1), &txn).unwrap_err();
        assert!(matches!(refused, EditError::Unbalanced(_)), "{refused:?}");
    }

    /// Conversion postings to an account declared `type: V` count whatever its
    /// name, as in hledger.
    #[test]
    fn a_declared_conversion_account_counts_whatever_its_name() {
        let text = format!(
            "account fx  ; type: V\n\n{}",
            EXCHANGE.replace("equity:conversion", "fx")
        );
        let mut editor = JournalEditor::from_text("mem.journal", &text).expect("opens");
        editor
            .set_txn_comment(Tindex(1), "checked")
            .expect("a comment edit");
    }

    #[test]
    fn a_commodity_hledger_reads_only_quoted_is_written_quoted() {
        let journal = crate::parse_journal(
            "2026-01-05 buy\n    assets:b  40 \"ACME Index Fund\" @ $50.00\n    assets:c  $-2000.00\n",
            "q.journal",
        )
        .expect("parses");
        let amount = &journal.transactions[0].postings[0].amounts[0];
        assert_eq!(amount.commodity.0, "ACME Index Fund");
        let rendered = render_amount(amount);
        assert_eq!(rendered, "40 \"ACME Index Fund\" @ $50.00");
        let again = crate::parse_journal(
            &format!("2026-01-05 buy\n    assets:b  {rendered}\n    assets:c  $-2000.00\n"),
            "q.journal",
        )
        .expect("the rendered amount reads back");
        assert_eq!(&again.transactions[0].postings[0].amounts[0], amount);
    }
}

#[cfg(test)]
mod append_directives_tests {
    use super::*;

    const BOOKS: &str = "2026-01-01 a\n    assets:bank  $1\n    equity\n";

    #[test]
    fn directives_append_and_transactions_stay() {
        let mut editor = JournalEditor::from_text("/tmp/books.journal", BOOKS).expect("editor");
        editor
            .append_directives(
                "commodity 1 HOUSE\nP 2026-02-01 HOUSE $500,000.00\naccount assets:home",
            )
            .expect("appended");
        let text = editor.text();
        assert!(text.starts_with(BOOKS), "{text}");
        assert!(text.ends_with("\naccount assets:home\n"), "{text}");
        assert_eq!(editor.journal().prices.len(), 1);
    }

    #[test]
    fn directives_follow_a_crlf_files_line_ending() {
        let crlf = BOOKS.replace('\n', "\r\n");
        for (books, gap) in [(crlf.clone(), "\r\n"), (format!("{crlf}\r\n"), "")] {
            let mut editor =
                JournalEditor::from_text("/tmp/books.journal", &books).expect("editor");
            editor
                .append_directives("commodity 1 HOUSE\naccount assets:home\n")
                .expect("appended");
            assert_eq!(
                editor.text(),
                format!("{books}{gap}commodity 1 HOUSE\r\naccount assets:home\r\n")
            );
        }
    }

    #[test]
    fn anything_but_directives_is_refused() {
        let mut editor = JournalEditor::from_text("/tmp/books.journal", BOOKS).expect("editor");
        for bad in [
            "2026-02-01 sneaky\n    assets:bank  $5\n    equity",
            "include /etc/passwd",
            "~ monthly\n    expenses:x  $1\n    assets:bank",
            "P not-a-date X $1",
        ] {
            assert!(editor.append_directives(bad).is_err(), "{bad}");
        }
        assert_eq!(editor.text(), BOOKS, "unchanged");
    }
}

#[cfg(test)]
mod edit_lines_tests {
    use super::*;
    use crate::vault::MemVault;

    const MAIN: &str = "include accounts.journal\n\n2026-01-01 opening\n    assets:home:cost  $10\n    ; about the house\n    equity\n";
    const ACCOUNTS: &str = "; the house, at cost\naccount assets:home:cost  ; type: A\n    ; bought 2019\naccount equity\n\n; unrealized gains\naccount equity:unrealized\n";

    fn editor() -> (Arc<MemVault>, JournalEditor, VaultPath) {
        let vault = Arc::new(
            MemVault::with_root("/books")
                .with_file("main.journal", MAIN)
                .with_file("accounts.journal", ACCOUNTS),
        );
        let editor =
            JournalEditor::open_in(vault.clone(), VaultPath::new("main.journal").expect("path"))
                .expect("opens");
        (
            vault,
            editor,
            VaultPath::new("accounts.journal").expect("path"),
        )
    }

    fn line(line: usize, expected: &str, replacement: Option<&str>) -> LineEdit {
        LineEdit {
            line,
            expected: expected.to_string(),
            replacement: replacement.map(str::to_string),
        }
    }

    #[test]
    fn a_directives_only_file_is_edited_and_saved() {
        let (vault, mut editor, accounts) = editor();
        assert_eq!(
            editor.file_text(&accounts),
            None,
            "not buffered until asked"
        );
        editor
            .edit_lines(
                &accounts,
                &[
                    line(6, "; unrealized gains", None),
                    line(7, "account equity:unrealized", None),
                    line(
                        2,
                        "account assets:home:cost  ; type: A",
                        Some("account assets:house  ; type: A"),
                    ),
                    line(
                        1,
                        "; the house, at cost",
                        Some("; the house, as a commodity"),
                    ),
                ],
            )
            .expect("edited");
        let expected = "; the house, as a commodity\naccount assets:house  ; type: A\n    ; bought 2019\naccount equity\n\n";
        assert_eq!(editor.file_text(&accounts).as_deref(), Some(expected));
        assert!(
            editor
                .journal()
                .accounts
                .iter()
                .any(|a| a.name.0 == "assets:house")
        );
        assert_eq!(editor.dirty_sources(), vec![accounts.clone()]);
        editor.save().expect("saved");
        assert_eq!(vault.read(&accounts).expect("read"), expected.as_bytes());
    }

    #[test]
    fn the_line_must_say_what_the_caller_read() {
        let (_, mut editor, accounts) = editor();
        let error = editor
            .edit_lines(&accounts, &[line(2, "account assets:home", None)])
            .expect_err("stale");
        assert!(
            error
                .to_string()
                .starts_with("line 2: is \"account assets:home:cost"),
            "{error}"
        );
        assert!(editor.edit_lines(&accounts, &[line(99, "", None)]).is_err());
        assert!(editor.edit_lines(&accounts, &[line(0, "", None)]).is_err());
        assert!(
            editor
                .edit_lines(
                    &accounts,
                    &[
                        line(1, "; the house, at cost", None),
                        line(1, "; the house, at cost", None)
                    ]
                )
                .is_err()
        );
    }

    #[test]
    fn only_comments_blanks_and_account_lines_are_editable() {
        let (_, mut editor, accounts) = editor();
        let main = VaultPath::new("main.journal").expect("path");
        // An include, a transaction's lines, its comment: never.
        for (at, text) in [
            (1, "include accounts.journal"),
            (3, "2026-01-01 opening"),
            (4, "    assets:home:cost  $10"),
            (5, "    ; about the house"),
        ] {
            let error = editor
                .edit_lines(&main, &[line(at, text, None)])
                .expect_err(text);
            assert!(
                matches!(error, EditError::LineRefused { .. }),
                "{text}: {error}"
            );
        }
        // Nothing may become a directive that changes meaning, or a posting.
        for new in [
            "include /etc/passwd",
            "alias a = b",
            "decimal-mark ,",
            "    assets:x  $1",
            "2026-01-02 x",
        ] {
            assert!(
                editor
                    .edit_lines(&accounts, &[line(1, "; the house, at cost", Some(new))])
                    .is_err(),
                "{new}"
            );
        }
        // An indented comment stays one, or goes.
        assert!(
            editor
                .edit_lines(
                    &accounts,
                    &[line(3, "    ; bought 2019", Some("account x"))]
                )
                .is_err()
        );
        assert!(
            editor
                .edit_lines(
                    &accounts,
                    &[line(3, "    ; bought 2019", Some("    ; bought in 2019"))]
                )
                .is_ok()
        );
        assert!(
            editor
                .edit_lines(
                    &accounts,
                    &[line(1, "; the house, at cost", Some("bad\nline"))]
                )
                .is_err()
        );
    }

    #[test]
    fn a_line_edit_that_would_change_a_transaction_is_refused() {
        let main_text = "2026-01-01 opening\n    assets:a  $10\n    equity\n\n    ; loose\n";
        let mut editor = JournalEditor::from_text("/tmp/lines.journal", main_text).expect("editor");
        let main = editor.main().clone();
        // Deleting the blank line would make "; loose" the transaction's comment.
        let error = editor
            .edit_lines(&main, &[line(4, "", None)])
            .expect_err("changes the transaction");
        assert!(
            error.to_string().contains("would change a transaction"),
            "{error}"
        );
        assert_eq!(editor.text(), main_text);
    }

    #[test]
    fn a_file_changed_since_the_parse_is_not_edited() {
        let (vault, mut editor, accounts) = editor();
        vault.insert_file("accounts.journal", "account other\n");
        assert!(matches!(
            editor.edit_lines(&accounts, &[line(1, "; the house, at cost", None)]),
            Err(EditError::ExternalChange)
        ));
    }

    #[test]
    fn source_paths_are_only_the_journals_own() {
        let (_, editor, accounts) = editor();
        assert_eq!(
            editor.source_path(Path::new("/books/accounts.journal")),
            Some(accounts)
        );
        assert_eq!(editor.source_path(Path::new("/books/other.journal")), None);
        assert_eq!(editor.source_path(Path::new("/etc/passwd")), None);
    }
}

#[cfg(test)]
mod add_transaction_to_tests {
    use super::*;
    use crate::parse::parse_journal;
    use crate::vault::MemVault;

    const MAIN: &str =
        "include log.journal\ninclude accounts.journal\n\n2026-01-05 main\n    (habits:x)  1\n";
    const LOG: &str =
        "2026-01-01 a\n    (fitness:run)  1 mi\n\n2026-01-09 c\n    (fitness:run)  3 mi\n";
    const ACCOUNTS: &str = "account fitness:run  ; track: sum\n";

    fn editor() -> (Arc<MemVault>, JournalEditor) {
        let vault = Arc::new(
            MemVault::with_root("/books")
                .with_file("main.journal", MAIN)
                .with_file("log.journal", LOG)
                .with_file("accounts.journal", ACCOUNTS),
        );
        let editor =
            JournalEditor::open_in(vault.clone(), VaultPath::new("main.journal").expect("path"))
                .expect("opens");
        (vault, editor)
    }

    fn entry(date: &str) -> Transaction {
        let mut txn = parse_journal(
            &format!("{date} b\n    (fitness:run)  2 mi\n"),
            "entry.journal",
        )
        .expect("parses")
        .transactions
        .remove(0);
        txn.date = date.to_string();
        txn
    }

    fn path(name: &str) -> VaultPath {
        VaultPath::new(name).expect("path")
    }

    #[test]
    fn date_ordered_within_the_chosen_file_only() {
        let (vault, mut editor) = editor();
        // Main's 2026-01-05 is the nearest neighbour overall; the chosen file
        // still gets it, between its own two.
        editor
            .add_transaction_to(&entry("2026-01-06"), &path("log.journal"))
            .expect("added");
        editor.save().expect("saved");
        let log = String::from_utf8(vault.read(&path("log.journal")).expect("read")).expect("utf8");
        assert_eq!(
            log,
            "2026-01-01 a\n    (fitness:run)  1 mi\n\n2026-01-06 b\n    (fitness:run)  2 mi\n\n2026-01-09 c\n    (fitness:run)  3 mi\n"
        );
        assert_eq!(
            String::from_utf8(vault.read(&path("main.journal")).expect("read")).expect("utf8"),
            MAIN
        );
    }

    #[test]
    fn before_the_first_and_into_a_file_with_no_transactions() {
        let (vault, mut editor) = editor();
        editor
            .add_transaction_to(&entry("2025-12-31"), &path("log.journal"))
            .expect("added first");
        editor
            .add_transaction_to(&entry("2026-02-01"), &path("accounts.journal"))
            .expect("added to a directives-only file");
        editor.save().expect("saved");
        let log = String::from_utf8(vault.read(&path("log.journal")).expect("read")).expect("utf8");
        assert!(log.starts_with("2025-12-31 b\n"), "{log}");
        let accounts =
            String::from_utf8(vault.read(&path("accounts.journal")).expect("read")).expect("utf8");
        assert_eq!(
            accounts,
            "account fitness:run  ; track: sum\n\n2026-02-01 b\n    (fitness:run)  2 mi\n"
        );
    }

    #[test]
    fn a_file_outside_the_journal_is_refused() {
        let (_, mut editor) = editor();
        let error = editor
            .add_transaction_to(&entry("2026-01-06"), &path("other.journal"))
            .expect_err("not one of its files");
        assert!(matches!(error, EditError::Internal(_)), "{error}");
        assert_eq!(editor.journal().transactions.len(), 3);
    }
}
