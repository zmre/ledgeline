//! `ledgeline-core` — the Ledgeline journal engine.
//!
//! Parses hledger journal files into an exact-decimal data model and serializes
//! a wire-compatible view of the journal. This crate ports the contracts
//! already proven in the TypeScript engine under `web/src/lib` (domain,
//! reports, holdings) and is verified against the hledger snapshots in
//! `fixtures/` (see the approved engine plan).
//!
//! Modules land per phase:
//! - `decimal` — exact `Dec` money type (Phase 1)
//! - `model`   — `Journal`/`Transaction`/`Posting`/`Amount` (Phase 1)
//! - `parse`   — journal-file parser (Phase 1)
//! - `wire`    — hledger 1.52 JSON serialization (Phase 1)
//! - `reports` / `budget` — native reports (Phase 3)
//! - `holdings` — average-cost stock-holdings engine (Phase 3d)
//! - `edit`    — ropey-based write path (Phase 5)
//! - `rules`   — format-preserving CSV import-rules (`*.rules`) model (Imports)
//! - `aliases` — `alias` directives: forwarding them to `hledger --alias`, and
//!   the one-line-wide span editor over them (Enhanced imports)
//! - `periodic` — `~` periodic transaction rules: the span editor that lets a
//!   budget goal be rewritten in place (Budget editor)
//! - `projections` — a what-if scenario read forward in time: the net income,
//!   cash and net worth it implies, and the runway (see
//!   `plans/22-projections.md`)
//! - `reimport` — matching a re-downloaded statement against the journal it was
//!   already imported into, by the bank's own row id (Import & rules II)
//! - `convert` — normalize OFX/QFX/spreadsheet/delimited statements to one
//!   tabular extract (Enhanced imports; see `plans/11-enhanced-import.md`)
//! - `qb_journal` — QuickBooks Online's grouped "Journal" report, which no CSV
//!   rules file can express (QuickBooks import; see
//!   `plans/17-quickbooks-journal-import.md`)
//! - `grouped_csv` — posting-row CSV (hledger `print -O csv`, Xero journals,
//!   GnuCash multi-line) grouped back into multi-posting transactions (plan 39
//!   Phase 4; see `plans/39-onboarding-offboarding.md`)
//! - `single_entry` — one-row-per-transaction app exports (YNAB, Monarch,
//!   Copilot) as two-posting transactions with transfers paired (plan 39 Phase 5)
//! - `qif` / `qif_import` — QIF and QMTF files read into the same multi-posting
//!   shape, and `book_import`, which recognises every such export (plan 39)
//! - `hledger_conf` — the `--alias` options an `hledger.conf` declares, and
//!   writing one into it (Enhanced imports)
//! - `hledger` — running the `hledger` binary (behind the `process` feature),
//!   the checks on arguments taken from untrusted input, and typed decoding of
//!   its JSON reports (plan 57 R1, shared by Ledgeline and Reporter)
//! - `date_shift` — moving a whole journal by whole months, so the sample
//!   ledger always ends in the current month
//! - `sample_books` — the sample books both apps open (the household and its
//!   invoiced side business), embedded and moved to the current month
//! - `title` — the derived "what am I looking at" title for the open journal
//! - `accounts` — `account NAME  ; tags...` declarations: the format-preserving
//!   span editor over them (Account list editor; see
//!   `plans/18-account-list-editor.md`)
//! - `review` — the transaction-review model: `reviewed:` state, the
//!   unknowns/recents queues, similar transactions and category suggestions
//!   (see `plans/32-transaction-review.md`)
//! - `matching` — transfer matching: pairing the two halves of a transfer on a
//!   clearing account and linking them with `match:` posting tags (see
//!   `plans/35-transfer-matching.md`)
//! - `export` — QIF (one file per commodity, with a loss report) and
//!   posting-row CSV matching hledger's `print -O csv` (see
//!   `plans/39-onboarding-offboarding.md`)
//! - `feeds` — bank sync's pure half: SimpleFIN tokens and responses, the CSV a
//!   sync rules file reads, possible-duplicate holding, and the `[sync]` tables
//!   of `ledgeline.toml` (see `plans/43-bank-sync.md`)

pub mod accounts;
pub mod accrual;
pub mod aliases;
pub mod assert_rules;
pub mod assertions;
pub mod assignments;
pub mod auto;
pub mod auto_balance;
pub mod auto_edit;
pub mod auto_form;
pub mod book_import;
pub mod convert;
pub mod date_shift;
pub mod decimal;
pub mod display;
// The directory walk `rules::discovery` and `projections::discovery` share.
// `pub` only for `list_books_files` (plan 49's assistant); the raw `scan`
// stays `pub(crate)` — the feature-specific path newtypes are the public
// surface, and a caller that could run the raw scan could get a path out of it
// without one.
pub mod dirscan;
pub mod edit;
pub mod export;
pub mod feeds;
pub mod grouped_csv;
pub mod hledger;
pub mod hledger_conf;
pub mod holdings;
pub(crate) mod intern;
pub mod journal_meta;
pub mod journals;
pub mod ledger_file;
pub mod lot_writer;
pub mod lots;
pub mod matching;
pub mod model;
pub mod new_ledger;
pub mod parse;
pub mod periodic;
pub mod pinned;
pub mod projections;
pub mod qb_import;
pub mod qb_journal;
pub mod qif;
pub mod qif_import;
pub mod query;
pub mod reimport;
pub mod reports;
pub mod review;
pub mod rules;
pub mod sample_books;
pub mod single_entry;
pub mod sort;
pub mod text;
pub mod time;
pub mod title;
pub mod ui_prefs;
pub mod vault;
pub mod view;
pub mod wire;

pub use decimal::{Dec, DecError};
pub use edit::{
    EditError, EditOp, Fingerprint, InsertPosition, JournalEditor, LineEdit, format_transaction,
    render_amount, upsert_tag,
};
pub use model::Journal;
pub use parse::{ParseError, parse_journal};
pub use reports::ReportError;

/// Ledgeline's sample household journal, `fixtures/sample.journal` byte for
/// byte (a ledgeline-server test pins it): the base of the [`sample_books`]
/// both apps open, and many tests' fixture. It lives here, in the engine
/// every app depends on, so each published crate carries it (a crates.io
/// package can't reach a sibling's folder).
pub const SAMPLE_JOURNAL: &str = include_str!("sample.journal");

/// The saved projection scenario that ships with the sample,
/// `fixtures/sample-projection.journal` byte for byte (pinned beside
/// [`SAMPLE_JOURNAL`]). The [`sample_books`] hold it as
/// [`SAMPLE_PROJECTION_FILE`], beside their journal, so the Projections tab
/// lists it.
pub const SAMPLE_PROJECTION: &str = include_str!("sample-projection.journal");

/// The name [`SAMPLE_PROJECTION`] is written under, beside the sample: a
/// `projection-*.journal` name is what the Projections tab lists first.
pub const SAMPLE_PROJECTION_FILE: &str = "projection-household-plan.journal";

/// Parse `text` and serialize its transactions to the hledger-compatible JSON
/// array in one step.
///
/// # Errors
/// Returns [`ParseError`] if the journal cannot be parsed. (The subsequent
/// serialization never fails for finite, well-formed input.)
pub fn parse_to_transactions_value(
    text: &str,
    source_name: &str,
) -> Result<serde_json::Value, ParseError> {
    let journal = parse_journal(text, source_name)?;
    // `to_value` cannot fail for our finite, string-keyed structures.
    Ok(wire::journal_to_value(&journal).unwrap_or(serde_json::Value::Null))
}
