//! The HTTP surface for **New Transactions** — dropping a statement file and
//! turning it into journal entries.
//!
//! Six routes, and this module is the only place they are wired:
//!
//! - `GET  /api/import/capabilities` — may this screen offer anything at all?
//! - `POST /api/import/stage`        — raw bytes in, preview + ranked rules out.
//! - `POST /api/import/dry-run`      — what would be imported, and what it costs.
//! - `POST /api/import/rules-revision` — have the rules files in play changed?
//! - `POST /api/import/candidates`   — the stage's candidate cards, ranked again.
//! - `POST /api/import/commit`       — write the CSV, run the import, report.
//! - `POST /api/import/save-csv`     — write the CSV and nothing else.
//! - `POST /api/import/sort`         — the confirmed format-preserving re-sort.
//! - `GET`/`PUT /api/prefs`          — the preferences store.
//!
//! `save-csv` is its own route rather than a `dry-run`/`commit` with null
//! handles. "No rules file fits this statement, keep the converted CSV anyway" is
//! a real state the spec requires the screen to offer, but a dry-run with no
//! rules file is *meaningless* — there is nothing to propose and nothing to
//! reconcile — so making `rulesId` and `journalId` nullable would encode a state
//! that cannot happen and would put a `null` check in front of every use of
//! either. A separate route with a two-field body cannot express it at all.
//!
//! Like [`rules_api`](crate::rules_api), this is deliberately thin: every
//! decision that could damage a user's file was made in the engine
//! ([`convert`](ledgeline_core::convert), [`matching`](ledgeline_core::rules::matching),
//! [`sort`](ledgeline_core::sort), [`journals`](ledgeline_core::journals)) or in
//! the subprocess module ([`hledger`](crate::hledger)), where it is
//! unit-testable. What lives here is **sequencing**, and the
//! sequencing is the part that is easy to get subtly and silently wrong.
//!
//! # The four sequencing rules the SERVER owns
//!
//! None of these may be left to the UI. A browser is not a security boundary,
//! and three of the four are wrong-answer bugs rather than error bugs — they
//! produce a plausible number nobody questions.
//!
//! 1. **A stage is materialised under the destination's own file name, with the
//!    destination's `.latest.NAME` copied in beside it — verbatim, and if it
//!    cannot be, the import is refused.** `hledger import` de-duplicates from a
//!    state file kept next to the *data file* and keyed to its name. A dry-run
//!    against a temp copy called anything else consults a state file that does
//!    not exist, reports every row as new, and then the real import silently
//!    drops the back-dated ones. The file is **not one date** — it repeats the
//!    newest date once per record sharing it, and the repeat count is what
//!    hledger skips by — so it is never parsed or rewritten on the way. A state
//!    file that is there and unreadable stops the import
//!    ([`refuse_unusable_dedup_state`]) rather than quietly becoming "there is
//!    none". See [`stage`](crate::stage).
//! 2. **`commit` writes the CSV to its FINAL destination first, then imports
//!    there**, so hledger writes `.latest` next to the file it will look for next
//!    time. Importing the temp copy and moving the CSV afterwards leaves the
//!    dedup state in a directory that is about to be deleted.
//! 3. **Balance verification concatenates. Never two `-f` flags.** This is fact 3
//!    in `docs/development/imports-internals.md` and it is the sharpest edge in the whole
//!    feature — see [`verify_balance`].
//! 4. **A balance assertion carries its commodity, and is refused before the
//!    import is applied.** A bare `= 2949.80` asserts a balance in the *empty*
//!    commodity, computes 0 and fails forever — fact 4 again, in our own output.
//!    See [`assertion_lines`] for the commodity, [`preflight_assertion`] for the
//!    ordering.
//!
//! # Security: the same five layers, one route at a time
//!
//! `POST /api/import/commit` is a **write-anywhere primitive** if any of its
//! three client-supplied handles can be turned into an arbitrary path. So:
//!
//! 1. **Syntactic validation before any filesystem call** ([`validate_relative_id`],
//!    [`bare_filename`], [`stage::StageId::parse`]) — decided on shape, so no
//!    route is an existence oracle.
//! 2. **Set membership, not path arithmetic.** A `rulesId` resolves only through
//!    [`Discovery::resolve`]; a `journalId` only by exact equality against
//!    [`journals::targets`] over the journal *this server has open*; a `stageId`
//!    only through [`StageArea::get`]. None of the three is joined onto a root to
//!    produce a path that is then used.
//! 3. **Confinement, file type, symlinks.** `csvPath` is the one handle that
//!    names a file which may not exist yet, so it cannot be resolved by
//!    membership; [`resolve_destination`] canonicalizes its *parent* and requires
//!    the result to sit inside the include root, then refuses a target that
//!    exists as anything but a regular file.
//! 4. **Content provenance.** The only bytes written to a CSV destination are
//!    [`convert::to_csv`] output over a staged upload; the only bytes appended to
//!    a journal are hledger's own, plus (on request) one assertion transaction
//!    built from typed fields and verified by `hledger check` *before* it is
//!    written.
//! 5. **No absolute path is ever echoed.** hledger puts absolute
//!    paths in its diagnostics — `imported N new transactions from bank.csv to
//!    /Users/…/main.journal` is real output — and those diagnostics are far too
//!    useful to withhold, so they are passed through a [`Redactor`] that rewrites
//!    the paths *we* supplied back into the relative handles the client already
//!    has.
//!
//! # Why nothing here is cached in [`AppState`]
//!
//! Neither the resolved `hledger` nor the loaded [`Prefs`] is held across
//! requests. Both are cheap (one `stat`-guarded spawn and one small file read),
//! and both describe *the machine*, not the journal: a user who installs hledger,
//! or points the preference at a different binary, must not be told for the rest
//! of the session that nothing changed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, HeaderName};
use axum::response::Response;
use ledgeline_core::aliases;
use ledgeline_core::book_import;
use ledgeline_core::convert::{
    self, ConvertError, ConvertNote, SourceFormat, StatementMeta, StatementSummary, Tabular,
};
use ledgeline_core::decimal::{Dec, MAX_RENDER_PLACES};
use ledgeline_core::edit::Fingerprint;
use ledgeline_core::hledger_conf;
use ledgeline_core::journals::{self, JournalTarget};
use ledgeline_core::model::Status;
use ledgeline_core::qb_journal::{ImportSource, QbJournal};
use ledgeline_core::reimport::{self, RowClassification};
use ledgeline_core::rules::matching::{self, Candidate, Ranking, Score, Signals};
use ledgeline_core::rules::{self, Discovery, RulesDoc, RulesPath};
use ledgeline_core::sort;
use ledgeline_core::vault::{Revision, Vault, VaultError, VaultPath};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::AppState;
use crate::alias_api::WireAlias;
use crate::app_dirs::AppDirs;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::hledger::{Hledger, HledgerError, Invocation, Output};
use crate::import_review::{
    self, StagedPlace, StagedText, WireOverride, WireRecords, WireRule, WireRulePreviewed,
    WireStagedTxn,
};
use crate::location::JournalLocation;
use crate::prefs::{self, Prefs};
use crate::redact::Redactor;
use crate::reports_api::compute;
use crate::review_api::BatchEditIn;
use crate::security::no_store_json as no_store;
use crate::stage::{self, CardsInPlay, RUN_BARE, RUN_WITH_LATEST, Stage, StageId};
use crate::workbook_sandbox;

// ===========================================================================
// Budgets
// ===========================================================================

/// The upload header carrying the dropped file's name.
pub(crate) const FILENAME_HEADER: &str = "x-ledgeline-filename";

/// The optional upload header choosing which statement of a multi-statement
/// OFX/QFX/QBO to convert: a zero-based index into the stage response's own
/// `statements` list. Absent means the first, which is every file's only one.
pub(crate) const STATEMENT_HEADER: &str = "x-ledgeline-statement";

/// How many preview rows one stage response carries.
///
/// The preview exists so a user can see that the conversion read their file the
/// way they expected; twenty rows answers that, and a statement with twelve
/// thousand rows must not turn into a twelve-thousand-row JSON body on the way
/// back to a browser that will render the first screenful.
const PREVIEW_ROWS: usize = 20;

/// How many columns of a preview row are carried, and how many characters of
/// each cell. Together these bound one preview at a few kilobytes regardless of
/// what the upload contained.
const PREVIEW_COLUMNS: usize = 64;
/// See [`PREVIEW_COLUMNS`].
const PREVIEW_CELL_CHARS: usize = 200;

/// How many rules files are read and pre-filtered per upload.
///
/// The discovery scan already caps what it returns; this bounds the *parse* on
/// top of it, because stage 1 has to read and parse each candidate before it can
/// reject it. Two hundred small files is a fraction of a second and is what
/// discovery already permits.
const MAX_PREFILTERED: usize = 200;

/// Longest client-supplied relative handle accepted, in bytes. `PATH_MAX` on
/// macOS; a handle longer than the platform's own limit cannot name a file that
/// exists. Same number, and the same argument, as `rules_api::MAX_ID_BYTES`.
const MAX_ID_BYTES: usize = 1024;

/// How many `/`-separated components a handle may have. Matches
/// `rules_api::MAX_ID_COMPONENTS`, which is the discovery scan's depth plus the
/// file name — a cap below that would refuse a handle the scan itself produced.
const MAX_ID_COMPONENTS: usize = 9;

/// Longest accepted `X-Ledgeline-Filename`, in bytes. Comfortably past any real
/// file name and short enough that a hostile header cannot make a response large
/// or a directory entry unwriteable.
const MAX_FILENAME_BYTES: usize = 255;

/// Longest accepted statement balance / account string. Both are echoed into
/// error messages and one of them is written into a journal, so both are bounded
/// before they are used.
const MAX_FIELD_CHARS: usize = 128;

/// How many status changes / conflicts one response lists individually.
///
/// The lists exist to be read, and nobody reads two thousand of them; a user who
/// reformatted their journal could otherwise turn every row of a year's
/// statement into a conflict entry. The counts beside each list are **not**
/// capped, so the number is always the true one and only the detail is bounded —
/// the same trade `PREVIEW_ROWS` makes. It bounds the reporting only: the status
/// flips a commit actually applies are not capped, because a cap on those would
/// silently leave a statement half-synced.
const MAX_ID_REPORTS: usize = 200;

/// How many field disagreements one conflicting row lists. A transaction has a
/// handful of fields and a couple of postings; past that the row is not "a
/// changed amount" but "a different transaction", and the first few say so.
const MAX_ID_DIFFS: usize = 8;

/// Wall-clock budget for an `import` or `print` run over a whole statement.
///
/// Longer than [`hledger::DEFAULT_TIMEOUT`](crate::hledger::DEFAULT_TIMEOUT)
/// because a real import parses the target journal as well as the CSV, and a
/// large journal on a cold page cache is legitimately slow. Still finite: the
/// desktop window must not be hostage to a hung child.
const IMPORT_TIMEOUT: Duration = Duration::from_secs(120);

/// Wall-clock budget for the two balance verifications, which parse the journal
/// through a pipe and compute one account's running total.
const BALANCE_TIMEOUT: Duration = Duration::from_secs(60);

/// hledger's `-I`, spelled out.
///
/// It goes on **exactly one** invocation — [`import_invocation`], the only one
/// that reads a target file in isolation — and the argument for it is at that
/// function, at length, because the next reader's instinct will be to delete it.
///
/// [`verify_balance`] and [`check_assertion`] deliberately carry neither, and
/// `no_balance_invocation_ignores_assertions` pins that.
///
/// The long spelling is used so the argv says what it does; `-I` is the same
/// flag and hledger accepts both.
const IGNORE_ASSERTIONS: &str = "--ignore-assertions";

// ===========================================================================
// Response wire types (native, camelCase)
// ===========================================================================

/// `GET /api/import/capabilities` — what the screen may offer at all.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCapabilities {
    hledger: WireHledger,
    formats: Vec<&'static str>,
    journals: Vec<WireJournal>,
    /// Every `alias` directive the journal declares, in file order, each saying
    /// whether it will be forwarded to this import and why not.
    ///
    /// Here rather than only on the dry-run because "what is in force" is a
    /// property of the journal, not of one upload — and because an alias the
    /// user wrote and Ledgeline refused needs somewhere to be visible even when
    /// nothing has been dropped on the screen yet.
    aliases: Vec<WireAlias>,
    /// `false` means no journal is bound to an editor, so nothing here can be
    /// written; the UI renders read-only and says why.
    editable: bool,
}

/// Whether a usable `hledger` was found, and if not, precisely why.
///
/// `reason` is a closed set the UI switches on; `message` is the sentence it
/// shows. Both are present exactly when `available` is `false`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireHledger {
    available: bool,
    /// hledger's own `MAJOR.MINOR` display, matching what `--version` prints.
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

impl From<&Result<Hledger, HledgerError>> for WireHledger {
    fn from(resolved: &Result<Hledger, HledgerError>) -> Self {
        match resolved {
            Ok(hledger) => Self {
                available: true,
                version: Some(hledger.version().to_string()),
                reason: None,
                message: None,
            },
            Err(error) => Self {
                available: false,
                version: None,
                reason: Some(hledger_reason(error)),
                message: Some(error.to_string()),
            },
        }
    }
}

/// The machine-readable half of [`WireHledger`].
///
/// Spelled out rather than derived from `Debug`, so a refactor in `ledgeline_core::hledger`
/// cannot silently rename a wire value. `timedOut` was not in the
/// original list — it arrived with `HledgerError::TimedOut`, which exists because
/// a hung binary and a missing one call for completely different advice.
const fn hledger_reason(error: &HledgerError) -> &'static str {
    match error {
        HledgerError::NotFound => "notFound",
        HledgerError::TooOld { .. } => "tooOld",
        HledgerError::Unrunnable => "unrunnable",
        HledgerError::TimedOut { .. } => "timedOut",
        // A build without `external-tools`: the SPA's existing "could not run
        // hledger" advice is the closest it has, and the message says why.
        HledgerError::Disabled => "unrunnable",
        // Only a caller that sets `Invocation::max_output` can see this, and
        // no import does; were one to, "could not run" is the honest summary.
        HledgerError::OutputTooLarge { .. } => "unrunnable",
    }
}

/// One journal file an import could be written to.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireJournal {
    id: String,
    label: String,
    txn_count: usize,
    last_txn_date: Option<String>,
    is_root: bool,
    writable: bool,
}

impl From<&JournalTarget> for WireJournal {
    fn from(target: &JournalTarget) -> Self {
        Self {
            id: target.id.clone(),
            label: target.label.clone(),
            txn_count: target.txn_count,
            last_txn_date: target.last_txn_date.clone(),
            is_root: target.is_root,
            writable: target.writable,
        }
    }
}

/// `POST /api/import/stage` — the converted upload, ranked against the user's
/// rules files.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireStage {
    /// Opaque. NOT a path, and not resolvable to one — see [`crate::stage`].
    stage_id: String,
    format: &'static str,
    preview: WirePreview,
    statement: Option<WireStatement>,
    /// Every statement of a multi-statement upload, in file order, or empty
    /// when it held one. The UI offers these; re-uploading with
    /// `X-Ledgeline-Statement: N` stages the `N`th.
    statements: Vec<WireStatementChoice>,
    /// Which of `statements` this stage converted. Zero when there is one.
    statement_index: usize,
    notes: Vec<WireNote>,
    candidates: Vec<WireCandidate>,
    /// A token for every rules file the candidate cards were ranked over — see
    /// [`candidates_revision`]. `POST /api/import/rules-revision` answers the
    /// same token for the files as they are now. `null` for an upload that has
    /// no candidate cards at all (a whole-book export).
    candidates_revision: Option<String>,
    defaults: WireDefaults,
}

/// One statement of a multi-statement upload, as a choice to offer.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireStatementChoice {
    account_hint: Option<String>,
    account_type: Option<String>,
    currency: Option<String>,
    ledger_balance: Option<String>,
    transactions: usize,
}

impl From<&StatementSummary> for WireStatementChoice {
    fn from(summary: &StatementSummary) -> Self {
        Self {
            account_hint: summary.account_hint.clone(),
            account_type: summary.account_type.clone(),
            currency: summary.currency.clone(),
            ledger_balance: summary.ledger_balance.clone(),
            transactions: summary.transactions,
        }
    }
}

/// The first rows of the converted CSV, clipped for display.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WirePreview {
    header: Option<Vec<String>>,
    rows: Vec<Vec<String>>,
    /// Every data row the conversion produced, not just the ones carried here.
    row_count: usize,
    /// The CONVERSION hit a cap, so `rowCount` is itself a lower bound. Not set
    /// merely because `rows` is a sample — it always is.
    truncated: bool,
}

/// What the format volunteered about the statement as a whole.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireStatement {
    account_hint: Option<String>,
    currency: Option<String>,
    ledger_balance: Option<String>,
    balance_as_of: Option<String>,
}

impl From<&StatementMeta> for WireStatement {
    fn from(meta: &StatementMeta) -> Self {
        Self {
            account_hint: meta.account_hint.clone(),
            currency: meta.currency.clone(),
            ledger_balance: meta.ledger_balance.clone(),
            balance_as_of: meta.balance_as_of.clone(),
        }
    }
}

/// A judgement the conversion made, tagged by `kind` so the UI can phrase each
/// one properly rather than showing a pre-rendered sentence.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum WireNote {
    SheetChosen {
        name: String,
        of: usize,
    },
    StatementChosen {
        of: usize,
    },
    DatesFromSerial {
        count: usize,
    },
    EncodingGuessed {
        label: String,
    },
    DelimiterSniffed {
        delimiter: String,
    },
    PreambleSkipped {
        lines: usize,
    },
    TrailerSkipped {
        lines: usize,
    },
    BlankRowsDropped {
        count: usize,
    },
    RaggedRows {
        count: usize,
    },
    BalanceMismatch {
        expected: String,
        computed: String,
    },
    /// Apple receipt email left out of the upload: rejected receipts (the
    /// first few by name, the rest counted in `more`) and emails that are not
    /// Apple receipts. The rest of the upload imports.
    #[serde(rename_all = "camelCase")]
    ReceiptsSkipped {
        receipts: Vec<crate::import_mail::SkippedReceipt>,
        more: usize,
        not_receipts: usize,
    },
}

impl From<crate::import_mail::Skipped> for WireNote {
    fn from(skipped: crate::import_mail::Skipped) -> Self {
        Self::ReceiptsSkipped {
            receipts: skipped.receipts,
            more: skipped.more,
            not_receipts: skipped.not_receipts,
        }
    }
}

impl From<&ConvertNote> for WireNote {
    fn from(note: &ConvertNote) -> Self {
        match note {
            ConvertNote::SheetChosen { name, of } => Self::SheetChosen {
                name: name.clone(),
                of: *of,
            },
            ConvertNote::StatementChosen { of } => Self::StatementChosen { of: *of },
            ConvertNote::DatesFromSerial { count } => Self::DatesFromSerial { count: *count },
            ConvertNote::EncodingGuessed { label } => Self::EncodingGuessed {
                label: label.clone(),
            },
            ConvertNote::DelimiterSniffed { delimiter } => Self::DelimiterSniffed {
                delimiter: delimiter.to_string(),
            },
            ConvertNote::PreambleSkipped { lines } => Self::PreambleSkipped { lines: *lines },
            ConvertNote::TrailerSkipped { lines } => Self::TrailerSkipped { lines: *lines },
            ConvertNote::BlankRowsDropped { count } => Self::BlankRowsDropped { count: *count },
            ConvertNote::RaggedRows { count } => Self::RaggedRows { count: *count },
            ConvertNote::BalanceMismatch { expected, computed } => Self::BalanceMismatch {
                expected: expected.clone(),
                computed: computed.clone(),
            },
        }
    }
}

/// One scored rules file.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCandidate {
    id: String,
    label: String,
    score: f32,
    signals: WireSignals,
    /// The first couple of transactions this rules file would produce, so the
    /// user can recognise their own data rather than trusting a number.
    sample: Vec<WireProposed>,
    /// The rules file's own top-level `account1` — the account every imported
    /// posting lands in, and therefore the only account a statement balance
    /// could sensibly be asserted against. The screen defaults the balance
    /// account to it.
    ///
    /// These two are a projection of fields
    /// [`DiscoveredRules`](ledgeline_core::rules::DiscoveredRules) already
    /// carries, and they are here because without
    /// them the SPA had to fetch the whole of `/api/rules` and join it onto this
    /// list by `id` to fill in one text box — a second round trip, a second
    /// scan of the journal directory, and a join whose failure mode is a
    /// silently empty field.
    #[serde(skip_serializing_if = "Option::is_none")]
    account1: Option<String>,
    /// The file's top-level `account2`, on the same terms. Carried for the same
    /// reason and in the same breath: the pair is what the rules file says the
    /// import is *between*, and a screen that shows one and not the other invites
    /// the question.
    #[serde(skip_serializing_if = "Option::is_none")]
    account2: Option<String>,
}

/// The evidence behind a score. Carried so the UI can say *why*: "4 postings
/// would have no amount" is actionable where "0.18" is not.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSignals {
    txns: usize,
    postings: usize,
    amountless_postings: usize,
    bare_commodity_amounts: usize,
    unknown_accounts: usize,
}

impl From<&Signals> for WireSignals {
    fn from(signals: &Signals) -> Self {
        Self {
            txns: signals.txns,
            postings: signals.postings,
            amountless_postings: signals.amountless_postings,
            bare_commodity_amounts: signals.bare_commodity_amounts,
            unknown_accounts: signals.unknown_accounts,
        }
    }
}

/// One sample transaction, flattened for display.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireProposed {
    date: String,
    description: String,
    postings: Vec<String>,
}

/// What the form starts out filled in with. Both are relative handles.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireDefaults {
    csv_path: String,
    /// A CSV named after the UPLOAD (per account, for a multi-account one),
    /// beside the top candidate's rules file — never after that rules file.
    /// What a NEW rules file is named from when candidates already exist:
    /// `csv_path` then names the candidate's own file, and a create under that
    /// name is refused because it is taken.
    upload_csv_path: String,
    journal_id: Option<String>,
}

/// `POST /api/import/dry-run` — the two shapes of the contract, as one type.
///
/// Untagged, so a success serialises as the full object and a failure as exactly
/// `{"ok": false, "stderr": "…"}`. `ok` is the discriminator the client reads;
/// there is no second tag, because a second tag would be a second thing that can
/// disagree with the first.
#[derive(Serialize)]
#[serde(untagged)]
enum WireDryRun {
    Proposed(Box<WireProposal>),
    Failed(WireDryRunRefused),
}

/// A dry-run hledger refused: the shared refusal shape, plus the rules
/// revision it was refused under, so an edit that fixes the rules file re-runs
/// it just as an edit to a working one does.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireDryRunRefused {
    #[serde(flatten)]
    failed: WireDryRunFailed,
    rules_revision: String,
}

/// A dry-run hledger completed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireProposal {
    /// Always `true`.
    ok: bool,
    /// hledger's **stdout**, verbatim (paths redacted): valid, re-parseable
    /// journal text. Never scraped for the entries themselves.
    entries: String,
    count: usize,
    /// hledger's **stderr**, verbatim (paths redacted): the
    /// `would import N new transactions from FILE:` status line.
    status: String,
    /// Rows `.latest` dedup would silently drop, or `null` when there is no
    /// dedup state to drop anything.
    skipped: Option<WireSkipped>,
    balance: Option<WireBalance>,
    /// What the journal's `alias` directives did to *these* entries, or `null`
    /// when none is in force. See [`alias_effect`].
    aliases: Option<WireAliasEffect>,
    /// The `ledgeline import …` command line that reproduces this import
    /// non-interactively, for the panel's copy affordance.
    ///
    /// Additive, and always present on a
    /// successful preview — there is no state in which this run exists and has no
    /// command line, so it is a `String` rather than an `Option`.
    ///
    /// **Not [`WireCliParity`], which is a different "cli" entirely** and sits a
    /// few fields above inside `aliases`. That one asks whether a *terminal
    /// `hledger`* would produce the same accounts as this screen, and is about
    /// `hledger.conf`'s `--alias`. This one is Ledgeline's own invocation. The
    /// names are deliberately unalike so a reader is never asked to tell them
    /// apart by context.
    ///
    /// Built by [`cli_argv`], the same function `ledgeline import` is parsed
    /// into, so what this says and what that does cannot drift. Carries only the
    /// relative handles this request already used — never an absolute path — so
    /// it is run from the journal's own directory, which is what the panel says.
    cli_command: String,
    /// What matching this statement's rows against the journal by id found, or
    /// `null` when the rules file declares no id. See [`WireIdMatches`].
    ///
    /// Additive and opt-in. `entries`
    /// and `count` above are already net of it — a row the journal demonstrably
    /// holds is not in the proposal this preview shows, and therefore not in the
    /// bytes the commit appends.
    id_matches: Option<WireIdMatches>,
    /// Why id matching is off for a statement whose rows DO carry an `id:`
    /// tag: our parser could not read hledger's proposal, and this is its
    /// error. `null` otherwise. A commit of the same import is refused, since
    /// it could not keep already-held rows out.
    id_matching_unavailable: Option<String>,
    /// Why `txns` is empty for a proposal that has entries: our parser could
    /// not read it back for review, and this is its error. `null` otherwise.
    review_unavailable: Option<String>,
    /// Every transaction in `entries`, in order, in the review queue's row
    /// shape — with the request's overrides applied, while each
    /// one's `fingerprint` is its GENERATED text's, the key an override echoes.
    txns: Vec<WireStagedTxn>,
    /// The raw CSV record behind each of `txns`, or `aligned: false`.
    records: WireRecords,
    /// How many of the request's overrides were applied — all of them, on a
    /// `200`. `entries` and `txns` already carry them.
    overrides: usize,
    /// What [`cli_command`](Self::cli_command) does NOT repeat: `plus N
    /// reviewed edits` when overrides were applied, else `null`.
    cli_note: Option<String>,
    /// [`RulesPath::in_play_token`] of the rules file this run read, taken
    /// before hledger ran: the chosen file and everything it `include`s.
    /// `POST /api/import/rules-revision` answers the same token for the files
    /// as they are now, and a client whose run carries a different one is
    /// showing a preview of rules that no longer exist, and runs it again.
    rules_revision: String,
}

/// The account rewrites the forwarded aliases performed on this import.
///
/// **Measured, not inferred.** The same dry-run is repeated with no `--alias` at
/// all and the two proposals are compared posting by posting, so the renames are
/// hledger's own answer rather than our reimplementation of its regex engine —
/// which the parser explicitly declines to attempt (see `parse.rs`). It is the
/// technique [`skipped_by_dedup`] already uses, for the same reason: the only
/// way to be sure what a subprocess did is to ask it twice.
///
/// It costs one extra `import --dry-run`, and only when the journal actually
/// declares an alias, which almost none do.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAliasEffect {
    /// How many aliases were handed to hledger for this import.
    forwarded: usize,
    /// The distinct account renames they caused here, in first-seen order.
    /// **Empty means the aliases matched nothing in this statement**, which is
    /// the UI's cue to stay quiet.
    renames: Vec<WireRename>,
    /// Whether this same import, run from a terminal, would come out the same.
    cli: WireCliParity,
}

/// Would a plain command-line `hledger import` produce these accounts too?
///
/// The question is not rhetorical. An `alias` directive in a journal is **not**
/// applied to an imported CSV — Ledgeline forwards it as `--alias`, which is the
/// only way it can reach one — so the same statement, the same rules file and the
/// same journal give a terminal `hledger import` different account names. Two
/// journals, silently, depending on which tool the user reached for.
///
/// An `hledger.conf` closes the gap because it applies to every hledger command.
/// So this reports whether one does, and offers to write one.
///
/// **`matches` is MEASURED**, on the same principle as [`WireAliasEffect`]'s
/// renames: the import is repeated with exactly the aliases a config file
/// supplies — which is exactly what a terminal would apply — and the two
/// proposals are diffed. Nothing here compares alias *strings* to decide it, so a
/// user who hand-wrote an equivalent mapping in a spelling of their own gets
/// silence rather than a lecture.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCliParity {
    /// True when a command-line import would write the same accounts.
    matches: bool,
    /// The accounts that would differ, command-line answer → Ledgeline's.
    /// Empty when `matches`.
    differences: Vec<WireRename>,
    /// The config file in force, relative to the journal's directory — or, when
    /// it sits above that directory, `../hledger.conf` repeated per level. Never
    /// an absolute path, and `null` when there is none.
    conf_path: Option<String>,
    /// The config in force is outside the journal's own directory, so Ledgeline
    /// will **report** rather than write there. See [`resolve_conf`].
    conf_outside: bool,
    /// A command word the config forces on every hledger invocation, which makes
    /// it break every command the user runs. `null` in the ordinary case.
    conf_hijacked_by: Option<String>,
    /// How many of the config's `--alias` options were NOT forwarded to this
    /// import, past `hledger_conf::MAX_CONF_ALIASES`. A terminal applies them,
    /// so a non-zero count is a divergence of its own. `0` in every real case.
    conf_unforwarded: usize,
    /// The `--alias` lines the one-click fix would add to the journal's own
    /// `hledger.conf` (the file it writes, whichever config is in force), shown
    /// before it is pressed because the conversion widens what the pattern
    /// matches.
    additions: Vec<String>,
    /// Aliases that cannot be expressed in a config file at all, each with the
    /// reason. Reported, never silently dropped.
    refusals: Vec<WireConfRefusal>,
    /// Echo this in `POST /api/import/hledger-conf`. Empty string when the file
    /// does not exist yet, which is itself the revision of "no file".
    revision: String,
    /// May the fix be offered? False when the config in force is outside the
    /// journal's directory, when the journal's own directory holds something
    /// that is not a regular file, or when editing is disabled.
    writable: bool,
}

/// One alias that cannot be written into a config file, and why.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireConfRefusal {
    /// The alias as it reads in the journal.
    pattern: String,
    /// Its replacement.
    replacement: String,
    /// A closed set the UI may switch on.
    reason: &'static str,
    /// The sentence to show.
    message: &'static str,
}

/// `POST /api/import/hledger-conf` — what was written.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireConfWritten {
    /// The file, relative to the journal's own directory. Always
    /// `hledger.conf`; carried so the UI never has to spell a path itself.
    conf_path: String,
    /// The file did not exist and was created.
    created: bool,
    /// The `--alias` lines added. Empty when the config already supplied them.
    added: Vec<String>,
    /// The new revision, for a subsequent write.
    revision: String,
}

/// One account rewrite an alias performed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRename {
    /// The account the rules file produced.
    from: String,
    /// The account the import will actually write.
    to: String,
}

/// A dry-run hledger refused. `stderr` is rendered verbatim in a `<pre>` — it
/// carries the `record:` echo that says which row broke, which no paraphrase of
/// ours would.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireDryRunFailed {
    /// Always `false`.
    pub(crate) ok: bool,
    pub(crate) stderr: String,
}

/// What `.latest` dedup would drop, and from when.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSkipped {
    older_than: String,
    count: usize,
}

/// What this statement's rows turned out to be, matched against the journal by
/// the row id its rules file writes (`comment id:%fitid`).
///
/// **`null` when the rules file declares no id**, which is every rules file
/// written before this feature existed and is byte-for-byte today's behaviour —
/// see [`reconcile_ids`]. Never an empty object: "there is no id to match on"
/// and "there is, and nothing matched" are different answers and the UI has to
/// be able to tell them apart.
///
/// The two counts answer "how much of this statement did I already have?"; the
/// two lists carry the rows a person has to look at. See
/// [`reimport`](ledgeline_core::reimport) for what may and may not follow from a
/// match — in short, an id match may keep a row *out* of an import and may sync
/// a clearing status, and may never do anything else.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireIdMatches {
    /// Rows no transaction in the journal claims. Imported as usual — subject,
    /// still, to hledger's own `.latest` dedup.
    new: usize,
    /// Rows the journal already holds, identically. Not imported, not edited.
    unchanged: usize,
    /// Rows whose only difference is the clearing status: the authorization
    /// hold that settled. Capped at [`MAX_ID_REPORTS`]; `statusChangedTotal` is
    /// the real number.
    status_changed: Vec<WireStatusChange>,
    /// How many there are, whether or not they all fit in the list.
    status_changed_total: usize,
    /// Rows the journal holds *differently* in some way a status flip cannot
    /// express. Never imported and **never edited** — this is the hand-edit the
    /// feature exists to protect. Capped at [`MAX_ID_REPORTS`].
    conflicting: Vec<WireConflict>,
    /// How many there are, whether or not they all fit in the list.
    conflicting_total: usize,
}

/// One clearing status this statement moved.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireStatusChange {
    /// The row id, as the rules file wrote it.
    id: String,
    /// What the journal says today: `unmarked`, `pending` or `cleared`.
    from: &'static str,
    /// What this statement says.
    to: &'static str,
    /// Whether it was actually written.
    ///
    /// Always `false` on a **dry-run**, which previews and writes nothing — the
    /// same rule the rest of this screen follows. On a **commit** it is `false`
    /// only for a transaction that lives outside the file this import writes to:
    /// the flip is confined to `journalId`, the one file this commit writes.
    /// Syncing a status into some other included file would write somewhere this
    /// request had no permission for.
    applied: bool,
}

/// One row the journal already holds differently.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireConflict {
    /// The row id, as the rules file wrote it.
    id: String,
    /// The journal transaction carrying this id (its tindex), so the client
    /// can show it whole or open it. Valid for the journal generation this
    /// answer was computed against only.
    index: u32,
    /// Every disagreement, in field order. Capped at [`MAX_ID_DIFFS`].
    diffs: Vec<WireFieldDiff>,
}

/// One field a conflicting row disagrees on.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireFieldDiff {
    /// What disagrees: `date`, `description`, `posting 2 amount`, …
    field: String,
    /// What the journal says today.
    existing: String,
    /// What this statement proposes.
    incoming: String,
}

/// The statement-balance reconciliation.
///
/// **All three amounts are in ONE representation** — the commodity hledger
/// reported for the account, applied to every field, both numerals at the same
/// scale. They are shown side by side, so `2949.80` (what the user typed) beside
/// `$2949.80` (what hledger answered) read as a mismatch at a glance even when
/// `matches` was `true`. See [`reconcile`].
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBalance {
    /// What the user typed, rendered in the commodity and at the scale of
    /// `computed`.
    statement: String,
    /// What hledger computed over journal + proposed.
    computed: String,
    matches: bool,
    /// `statement - computed`, in the same commodity, or `null` when either side
    /// is not a number this engine can subtract (a multi-commodity balance, most
    /// likely).
    difference: Option<String>,
}

/// `POST /api/import/commit` — what was written.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCommit {
    csv_written: String,
    journal_written: String,
    imported: usize,
    ordering: WireOrdering,
    /// What matching this statement's rows against the journal by id found, or
    /// `null` when the rules file declares no id. See [`WireIdMatches`]. The
    /// same type the dry-run carries, so one decoder serves both; here its
    /// `statusChanged[].applied` reports what was actually written.
    id_matches: Option<WireIdMatches>,
    /// How many overrides the appended transactions carry.
    overrides: usize,
    /// How many existing journal transactions `journalEdits` changed, in the
    /// same write.
    journal_edited: usize,
}

/// `POST /api/import/save-csv` — the CSV was kept, and nothing else happened.
///
/// Deliberately a subset of [`WireCommit`] rather than the same type with holes
/// in it: there is no journal, no count and no ordering on this path, and
/// sending `journalWritten: null, imported: 0, ordering: {inOrder: true}` would
/// be three fields whose only job is to be ignored. The SPA's `CommitResult`
/// decoder already reads a missing `journalWritten` as "no journal was touched".
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSavedCsv {
    csv_written: String,
}

/// Whether the journal is still in date order after the import, and what a
/// re-sort would move.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireOrdering {
    in_order: bool,
    moves: Vec<WireMove>,
    /// Transactions the `autoSortJournal` preference's re-sort already moved
    /// (0 when it is off or nothing was out of order). Non-zero means the
    /// imported rows are no longer at the end of the file.
    sorted: usize,
}

/// One transaction a re-sort would move.
///
/// `pub(crate)`: `qb_journal_api`'s per-file ordering report reuses this
/// exact shape rather than growing a second one for the same "what a re-sort
/// would move" fact.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireMove {
    date: String,
    description: String,
    from_line: u32,
    to_line: u32,
}

impl From<&sort::Move> for WireMove {
    fn from(moved: &sort::Move) -> Self {
        Self {
            date: moved.date.clone(),
            description: moved.description.clone(),
            from_line: moved.from_line,
            to_line: moved.to_line,
        }
    }
}

/// `POST /api/import/sort` — how many transactions moved.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSorted {
    moved: usize,
}

/// `GET`/`PUT /api/prefs`.
///
/// `hledgerPath` is the one place an absolute path legitimately appears in an
/// `/api/*` body: it is the caller's own value, echoed back so the settings form
/// can show what is stored. Nothing here is a path *this server resolved*.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WirePrefs {
    #[serde(default)]
    hledger_path: Option<String>,
}

impl From<&Prefs> for WirePrefs {
    fn from(prefs: &Prefs) -> Self {
        Self {
            hledger_path: prefs
                .hledger_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
        }
    }
}

// ===========================================================================
// Request wire types
// ===========================================================================

/// The `dry-run` body, and — with one more field — the `commit` body.
///
/// `deny_unknown_fields`, like the rules save path and for the same reason: the
/// SPA and this server ship in one binary, so strictness costs nothing, and a
/// typo'd key silently meaning "use the default" is exactly how a commit lands
/// somewhere nobody asked for.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDryRunRequest {
    stage_id: String,
    rules_id: String,
    csv_path: String,
    journal_id: String,
    #[serde(default)]
    balance: Option<String>,
    #[serde(default)]
    balance_account: Option<String>,
    /// Review edits to staged transactions, applied to the
    /// regenerated proposal after a fingerprint check. Absent means none.
    #[serde(default)]
    overrides: Vec<WireOverride>,
}

/// The `commit` body: the dry-run's, plus whether to write the statement balance
/// into the journal as an assertion, plus review edits to EXISTING journal
/// transactions — the batch route's `edits`, applied under the
/// same lock and in the same write as the append.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireCommitRequest {
    #[serde(flatten)]
    plan: WireDryRunRequest,
    #[serde(default)]
    write_assertion: bool,
    #[serde(default)]
    journal_edits: Vec<BatchEditIn>,
}

/// The `rule-preview` body: the dry-run's four handles — the
/// stage, the rules file, and the destination and journal that decide which
/// rows are in THIS import — plus the candidate rule.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireRulePreviewRequest {
    stage_id: String,
    rules_id: String,
    csv_path: String,
    journal_id: String,
    rule: WireRule,
}

/// `POST /api/import/rule-preview` — a preview, or hledger's refusal of the
/// rules file with the candidate in it (a bad regex, most often), verbatim.
#[derive(Serialize)]
#[serde(untagged)]
enum WireRulePreview {
    Previewed(WireRulePreviewed),
    Failed(WireDryRunFailed),
}

/// The `save-csv` body: a staged upload and where to keep it.
///
/// **Two fields, and neither of them is nullable.** This is the whole of the
/// "no rules file fits, keep the CSV anyway" path, which the spec requires the
/// screen to offer. The alternative — making `rulesId` and `journalId` optional
/// on [`WireDryRunRequest`] — would let a caller ask for a dry-run with nothing
/// to run, a commit with nothing to import, and a balance assertion against no
/// journal; three states that cannot happen, each needing a `null` check at
/// every use. A body that cannot express them is the cheaper guarantee.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireSaveCsvRequest {
    stage_id: String,
    csv_path: String,
}

/// The `sort` body.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireSortRequest {
    journal_id: String,
}

/// The `hledger-conf` body — **one field, and it is not the content**.
///
/// The client says only *which bytes it planned against*; what to write is
/// recomputed here from the journal's own `alias` directives. That is security
/// layer 4 (content provenance) applied to a new write target: a body carrying
/// the lines to write would make this route a write-arbitrary-text primitive
/// aimed at a file hledger executes options out of, which is a considerably worse
/// thing to own than the rules editor's.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireConfRequest {
    /// The revision the caller read. The empty string means "there was no file".
    revision: String,
}

// ===========================================================================
// Security layer 1: shape, before any filesystem call
// ===========================================================================

/// The caller's own string, escaped and clipped, ready for an error body.
///
/// `{:?}` escapes control characters, so a NUL or an ANSI escape sequence in a
/// hostile handle reaches a terminal or a dialog as `\u{0}` rather than as
/// itself. Byte-for-byte the argument `rules_api::quoted` makes.
pub(crate) fn quoted(value: &str) -> String {
    /// Long enough for any real handle, short enough that a hostile one cannot
    /// make a response large.
    const MAX_QUOTED_CHARS: usize = 120;
    let clipped: String = value.chars().take(MAX_QUOTED_CHARS).collect();
    if clipped.len() < value.len() {
        format!("{clipped:?}…")
    } else {
        format!("{clipped:?}")
    }
}

/// Reject a relative handle that could not name a file inside the journal
/// directory — on SHAPE alone, before anything touches the filesystem.
///
/// Refused: empty; over [`MAX_ID_BYTES`]; more than [`MAX_ID_COMPONENTS`]
/// components; a leading `/`; a `\` anywhere (a Windows separator, which would
/// make `..\` a traversal on one platform and a filename on another); an empty,
/// `.` or `..` component; a `:` (a Windows drive letter, and an NTFS/macOS
/// alternate data stream); any ASCII control character; and anything not ending
/// in `suffix` when one is required.
///
/// **This is not what provides confinement.** For `rulesId` and `journalId` that
/// is set membership; for `csvPath` it is [`resolve_destination`]. This layer
/// exists so that a bug in one of those is not the only thing standing between a
/// caller's string and a path.
fn validate_relative_id(id: &str, what: &str, suffix: Option<&str>) -> Result<(), AppError> {
    let components: Vec<&str> = id.split('/').collect();
    let well_formed = !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && !id.starts_with('/')
        && !id.contains('\\')
        && !id.contains(':')
        && !ledgeline_core::text::has_ascii_control(id)
        && components.len() <= MAX_ID_COMPONENTS
        && components
            .iter()
            .all(|part| !part.is_empty() && *part != "." && *part != "..")
        && suffix.is_none_or(|suffix| ends_with_suffix(id, suffix));
    if well_formed {
        return Ok(());
    }
    let requirement = suffix.map_or_else(String::new, |suffix| {
        format!(", and it must end in `{suffix}`")
    });
    Err(AppError::BadRequest(format!(
        "{} is not a usable {what}: it is a path relative to the journal directory, \
         forward-slash separated, at most {MAX_ID_COMPONENTS} plain components and \
         {MAX_ID_BYTES} bytes{requirement}",
        quoted(id)
    )))
}

/// Does `id` end in `suffix`, matched ASCII-case-insensitively?
///
/// Compared as BYTES: slicing a `&str` at a fixed offset from the end could land
/// mid-code-point and panic, while `[u8]` has no such hazard and every suffix
/// here is pure ASCII.
fn ends_with_suffix(id: &str, suffix: &str) -> bool {
    let (bytes, suffix) = (id.as_bytes(), suffix.as_bytes());
    bytes.len() > suffix.len() && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The upload's `X-Ledgeline-Filename`, as a bare name.
///
/// **Refused, not silently stripped.** A header of `../../.bashrc` is either an
/// attack or a bug; quietly treating it as `.bashrc` and carrying on hides both.
/// The name is used for format detection and for the destination default, so it
/// is validated before it is used *for anything*.
pub(crate) fn bare_filename(headers: &HeaderMap) -> Result<String, AppError> {
    let malformed = |raw: &str| {
        AppError::BadRequest(format!(
            "{} is not a usable file name: {FILENAME_HEADER} must carry a single plain file name, \
             with no directory separators, no `..`, and no control characters",
            quoted(raw)
        ))
    };
    let raw = headers
        .get(HeaderName::from_static(FILENAME_HEADER))
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "this upload has no {FILENAME_HEADER} header, so there is no way to tell what kind \
                 of file it is"
            ))
        })?;
    let name = raw.trim();
    let well_formed = !name.is_empty()
        && name.len() <= MAX_FILENAME_BYTES
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !ledgeline_core::text::has_ascii_control(name);
    well_formed
        .then(|| name.to_string())
        .ok_or_else(|| malformed(raw))
}

/// A short single-line field, bounded and free of anything that could not belong
/// in one.
///
/// Used for the statement balance, which is written into a journal — so a
/// newline or a control character is a correctness requirement rather than
/// tidiness. A LEADING `-` IS ALLOWED HERE and that is the point: a credit-card
/// statement balance is negative (`-3238.65`, for
/// example), and refusing one would make the reconciliation unusable for exactly
/// the accounts people most want to reconcile.
fn plain_field(value: &str, what: &str) -> Result<String, AppError> {
    let trimmed = value.trim();
    let well_formed = !trimmed.is_empty()
        && trimmed.chars().count() <= MAX_FIELD_CHARS
        && !trimmed.chars().any(char::is_control);
    well_formed.then(|| trimmed.to_string()).ok_or_else(|| {
        AppError::BadRequest(format!(
            "{} is not a usable {what}: it must be a single line of at most {MAX_FIELD_CHARS} \
             characters",
            quoted(value)
        ))
    })
}

/// [`plain_field`], and additionally shaped like an account name rather than an
/// option, a comment, or two fields.
///
/// For the balance ACCOUNT, which plays two roles and is checked for both. It
/// becomes a positional query argument to `hledger balance`, and it is also
/// written verbatim into the posting line [`assertion_lines`] appends to the
/// journal — so anything that changes where hledger thinks the NAME ends is a
/// correctness problem, not tidiness.
///
/// 1. **A leading `-`.** `Invocation` passes arguments as a `Vec<OsString>` with
///    no shell in sight, so there is nothing to quote — but a value beginning
///    with `-` is still read by hledger's own parser as a flag, and there is no
///    `--` terminator on a query.
/// 2. **A `;`.** There is no end-of-line comment *inside* an account name: the
///    name runs to the two-space separator, so `assets:bank ; note` is one
///    account whose name contains a semicolon. Verified against hledger 1.52 —
///    `hledger accounts` reports `assets:bank ; note` alongside `assets:bank`.
///    This is the same defect `rules::account_comment_warning` exists for,
///    arriving through a different door, and it is not hypothetical: it has
///    already put real transactions into an account named for its own comment.
///    It can even pass the [`check_assertion`] gate — a phantom account has a
///    zero balance, so asserting `$0` against it succeeds and the line lands.
/// 3. **Two spaces in a row.** That *is* the separator between an account name
///    and its amount on a posting line, so `assets:bank  checking` would be read
///    as the account `assets:bank` with an amount of `checking`. hledger refuses
///    the result outright, which at least fails closed, but it fails with a
///    parse error about an unexpected `$` that says nothing about the real
///    cause.
///
/// **`#` is deliberately NOT refused**, for the reason it is not flagged in a
/// rules file either: `assets:card #1234` is a plausible account name. The
/// reasoning is in fact *stronger* here. `#` opens a comment in a journal only
/// at the very start of a line, and [`assertion_lines`] always writes the
/// account indented by four spaces, so it can never land in that column.
/// Confirmed against hledger 1.52: `assets:card #1234` round-trips through
/// `hledger accounts` intact.
///
/// No account name can contain any of the three refused shapes — hledger cannot
/// represent them — so refusing them costs nothing.
fn argument_field(value: &str, what: &str) -> Result<String, AppError> {
    let field = plain_field(value, what)?;
    if field.starts_with('-') {
        return Err(AppError::BadRequest(format!(
            "{} is not a usable {what}: it may not begin with `-`, which hledger would read as an \
             option rather than a name",
            quoted(value)
        )));
    }
    if field.contains(';') {
        return Err(AppError::BadRequest(format!(
            "{} is not a usable {what}: it may not contain `;`. An account name has no end-of-line \
             comment — it runs to the end of the field — so the `;` would not start one. The \
             journal would gain a real account whose NAME is that entire string, semicolon and \
             note included",
            quoted(value)
        )));
    }
    if field.contains("  ") {
        return Err(AppError::BadRequest(format!(
            "{} is not a usable {what}: it may not contain two spaces in a row, which is what \
             separates an account name from its amount, so hledger would stop reading the name at \
             them and try to take the rest as a number",
            quoted(value)
        )));
    }
    Ok(field)
}

// ===========================================================================
// Security layers 2 and 3: resolution
// ===========================================================================

/// The `404` every resolution failure returns.
///
/// **Identical for every cause**, so the route cannot be used to tell "not
/// there" from "not a regular file" from "outside the root". It names the
/// caller's own handle and nothing else.
pub(crate) fn unresolved(what: &str, id: &str) -> AppError {
    AppError::NotFound(format!(
        "no {what} {} is available beside this journal",
        quoted(id)
    ))
}

/// The open journal's storage — its vault and main file — or the `404` that says
/// there is none.
///
/// Answering the ordinary resolution failure — rather than a distinct "no
/// journal open" — keeps every route from distinguishing the two, the same rule
/// `rules_api::document` follows. Taken from ONE snapshot, so the journal a
/// route reasons about and the storage it writes are the same open journal.
fn books(state: &AppState, what: &str, id: &str) -> Result<Arc<JournalLocation>, AppError> {
    state
        .snapshot()
        .storage()
        .ok_or_else(|| unresolved(what, id))
}

/// A real filesystem path for `path`, for handing to `hledger` — the
/// only reason this module ever asks for one. Every read and write of the
/// journal tree itself goes through the vault.
fn native(location: &JournalLocation, path: &VaultPath) -> Result<PathBuf, AppError> {
    Ok(location.local_path(path, "importing a statement")?)
}

/// Resolve a `journalId` to the file it names.
///
/// Layer 2, exactly as `Discovery::resolve` is for a rules id: the handle is
/// matched by **string equality against [`journals::targets`]**, which is a
/// projection of the files *this parse actually read*, and then required to be
/// one of the parse's own source files ([`JournalLocation::source_path`]) — so a
/// handle can only ever name a file the include guard already admitted.
///
/// A target the engine flagged as not writable (a symlink, a directory, a file
/// outside the include root) is refused with a `400` rather than a `404`: the
/// handle *did* resolve, and telling the user their journal is a symlink is
/// information they need.
fn resolve_journal(
    state: &AppState,
    location: &JournalLocation,
    id: &str,
) -> Result<(VaultPath, JournalTarget), AppError> {
    validate_relative_id(id, "journal id", None)?;
    let snapshot = state.snapshot();
    let target = location
        .targets(&snapshot.journal)
        .into_iter()
        .find(|target| target.id == id)
        .ok_or_else(|| unresolved("journal", id))?;
    if !target.writable {
        return Err(AppError::BadRequest(format!(
            "{} cannot be imported into: an import target must be a regular file inside the \
             journal's own directory, not a symlink or a directory",
            quoted(id)
        )));
    }
    // The handle came out of `targets`, which derived it from this path; the
    // membership test is what makes that round trip a checked fact rather than
    // an assumption.
    location
        .source_path(&snapshot.journal, id)
        .map(|path| (path, target))
        .ok_or_else(|| unresolved("journal", id))
}

/// Resolve a `csvPath` to the file it will be written to.
///
/// This is the one handle that names a file which need not exist, so it cannot
/// be resolved by membership in anything. Layer 3 does the work instead:
///
/// 1. the handle is already known to have only plain components (layer 1), so
///    joining it onto the root cannot escape lexically;
/// 2. its **parent directory** is canonicalized through the vault — which
///    resolves every symlink in the chain — and required to sit inside the
///    include root, so a directory symlink pointing out of the tree is refused;
/// 3. an existing target must be a **regular file**: [`Vault::stat`] never
///    follows a link, so a symlink answers on its own file type, and a
///    directory or a FIFO is refused for the same reason `rules::discover`
///    refuses one.
fn resolve_destination(location: &JournalLocation, csv_path: &str) -> Result<VaultPath, AppError> {
    validate_relative_id(csv_path, "CSV destination", Some(".csv"))?;
    let root = location.root_dir();
    let candidate = root.join(csv_path).map_err(|error| match error {
        // Windows refuses such a name while parsing; say why, as a create would.
        ledgeline_core::vault::VaultPathError::NotPortable { .. } => not_portable_csv(&error),
        _ => unresolved("CSV destination", csv_path),
    })?;
    let (dir, name) = candidate
        .parent()
        .zip(candidate.file_name().map(str::to_string))
        .ok_or_else(|| unresolved("CSV destination", csv_path))?;

    let dir = location
        .vault()
        .canonicalize(&dir)
        .map_err(|_| unresolved("CSV destination", csv_path))?;
    if !dir.starts_with(&root) {
        return Err(unresolved("CSV destination", csv_path));
    }
    let destination = dir
        .child(&name)
        .map_err(|_| unresolved("CSV destination", csv_path))?;
    match location.vault().stat(&destination) {
        // Nothing there yet: exactly the common case for a fresh statement —
        // and a CREATE, so the name must be one Windows can hold too (an
        // existing file keeps whatever name it already has).
        Err(_) | Ok(None) => destination
            .check_portable_name()
            .map(|()| destination)
            .map_err(|error| not_portable_csv(&error)),
        Ok(Some(entry)) if entry.is_file() => Ok(destination),
        Ok(Some(_)) => Err(AppError::BadRequest(format!(
            "{} cannot be written: a CSV destination must be a regular file, not a symlink, a \
             directory or a device",
            quoted(csv_path)
        ))),
    }
}

/// The refusal of a new CSV name Windows could not hold.
fn not_portable_csv(error: &ledgeline_core::vault::VaultPathError) -> AppError {
    AppError::BadRequest(format!("{error}. Choose another name for the CSV."))
}

/// Resolve a `rulesId` through the discovery scan — the only id → rules-file
/// resolution in this codebase, by exact string equality against a set scanned
/// in this request.
pub(crate) fn resolve_rules(discovery: &Discovery, id: &str) -> Result<RulesPath, AppError> {
    validate_relative_id(id, "rules file id", Some(".rules"))?;
    discovery
        .resolve(id)
        .map(|found| found.path().clone())
        .ok_or_else(|| unresolved("rules file", id))
}

/// Resolve a `stageId` through the staging area — see [`crate::stage`].
fn resolve_stage(state: &AppState, raw: &str) -> Result<std::sync::Arc<Stage>, AppError> {
    StageId::parse(raw)
        .and_then(|id| state.stages().get(&id))
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "{} is not a staged upload this server is holding; drop the file again",
                quoted(raw)
            ))
        })
}

// ===========================================================================
// hledger.conf — the second home an account alias can live in
// ===========================================================================

/// The `hledger.conf` in force for this journal, if there is one.
///
/// "In force" is hledger's own answer ([`hledger_conf::locate_conf_for`]), with
/// one narrowing: the search starts at the **journal's** directory rather than
/// the process's working directory, because a server process's working
/// directory is an accident of how it was launched while the journal's
/// directory is where a user runs hledger for these books. Then each parent,
/// then `~/.hledger.conf`, then the XDG file — the same locator Settings ›
/// hledger config reads, so the two always agree about which file this is.
struct ConfInForce {
    /// A client-safe handle for the wire: `hledger.conf`, `../hledger.conf`
    /// repeated per level above the journal's directory, `~/.hledger.conf`, or
    /// the XDG file's `~`-relative name. Never an absolute path.
    id: String,
    /// It is not the journal's own `hledger.conf`, so this alias fix reads it
    /// and will not write it (Settings › hledger config does).
    outside: bool,
    /// The `--alias` values it gives an import, general section then `[import]`,
    /// up to [`hledger_conf::MAX_CONF_ALIASES`].
    aliases: Vec<String>,
    /// How many more it declares past that cap, which a terminal applies and
    /// this import does not.
    unforwarded: usize,
    /// A command word it forces on every hledger invocation, if it forces one.
    hijacked_by: Option<String>,
}

/// Find and read the config file in force, if any. Never an error: a config file
/// that cannot be read is a config file we do not have.
///
/// The search ([`hledger_conf::locate_conf_for`]) looks inside the vault, then —
/// on the desktop, where the vault has a real directory — upward from the
/// journal's directory and on to the user-level files, as a terminal `hledger`
/// would. A vault with no local path stops at its root.
///
/// Security layer 5: the handle is `../hledger.conf` or `~/.hledger.conf`, never
/// `/Users/someone/hledger.conf`. The number of `../` levels is real
/// information — it is how the user finds the file — and it discloses nothing a
/// relative rules id does not.
fn conf_in_force(
    location: &JournalLocation,
    user: &hledger_conf::UserConfDirs,
) -> Option<ConfInForce> {
    let located = hledger_conf::locate_conf_for(&**location.vault(), &location.root_dir(), user)?;
    let text = located.read(&**location.vault()).ok()?;
    let (aliases, unforwarded) = hledger_conf::forwarded(hledger_conf::alias_arguments(
        &text,
        hledger_conf::IMPORT_COMMAND,
    ));
    Some(ConfInForce {
        id: located.handle(),
        outside: located.origin != (hledger_conf::ConfOrigin::Ledger { levels: 0 }),
        aliases,
        unforwarded,
        hijacked_by: hledger_conf::hijacks_command(&text),
    })
}

/// The config file this server may write: `hledger.conf` in the journal's **own**
/// directory, and nowhere else.
///
/// # Why the location is not negotiable
///
/// This is a new write target and it gets the same discipline as every other one
/// here, which for a location means: the journal's directory is the tree the user
/// pointed us at, so it is the whole of the tree we write in.
///
/// **`$HOME/.hledger.conf` and the XDG config dir are never written**, though
/// hledger would read either. They are outside that tree, they affect every set
/// of books on the machine rather than these ones, and a desktop application
/// quietly editing a home-directory dotfile is not a thing to do. A config in
/// force above the journal's directory is likewise reported and not touched.
///
/// # The guards, in order
///
/// 1. The path is built from the include root and one fixed file name — there is
///    no client-supplied component anywhere in it, so layers 1 and 2 have nothing
///    to check.
/// 2. `parse::confine`, the same containment `include` and the rules scan use,
///    applied to the parent. It resolves links first, so a journal directory
///    that is itself reached through a symlink is resolved before the
///    comparison.
/// 3. [`Vault::read_pinned`], which does not follow links (`pinned.rs` under a
///    `LocalVault`): the target must be absent or a **regular file**. A
///    symlinked `hledger.conf` pointing at `~/.bashrc` is refused, and so is a
///    FIFO (opened non-blocking and refused on its `fstat`), which would
///    otherwise hang the request forever on `read`. The [`Revision`] it returns
///    is what the write later insists on finding.
struct ConfTarget {
    /// Where it is in the journal's vault.
    path: VaultPath,
    /// The wire handle. Always `hledger.conf`.
    id: String,
    text: String,
    exists: bool,
    /// A fingerprint of the bytes, or `""` for a file that does not exist. The
    /// empty string is a real revision — "there was nothing here" — and a write
    /// that echoes it is refused if a file has appeared since.
    revision: String,
    writable: bool,
    /// What was read — identity and raw bytes' fingerprint — for the write.
    /// `None` when nothing was read.
    read: Option<Revision>,
}

fn resolve_conf(location: &JournalLocation) -> ConfTarget {
    let root = location.root_dir();
    let absent = |path: VaultPath, writable: bool| ConfTarget {
        path,
        id: hledger_conf::CONF_NAME.to_string(),
        text: String::new(),
        exists: false,
        revision: String::new(),
        writable,
        read: None,
    };
    // Guard 2. The parent is the root itself, so this is cheap — and it is here
    // because "cheap and obviously true today" is how a containment check stops
    // being performed at all.
    let Some(directory) = ledgeline_core::parse::confine(&**location.vault(), &root, &root) else {
        return absent(root, false);
    };
    let Ok(path) = directory.child(hledger_conf::CONF_NAME) else {
        return absent(root, false);
    };
    // Guard 3. Lossy, as `hledger_conf::read_in` is: the revision stays a hash
    // of the text, and the read revision holds the raw bytes' fingerprint for
    // the write.
    match location
        .vault()
        .read_pinned(&path, Some(hledger_conf::MAX_CONF_BYTES))
    {
        Ok((bytes, read)) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            ConfTarget {
                revision: Fingerprint::of_bytes(text.as_bytes()).token(),
                id: hledger_conf::CONF_NAME.to_string(),
                exists: true,
                writable: true,
                text,
                path,
                read: Some(read),
            }
        }
        Err(error) if error.is_not_found() => absent(path, true),
        // Past `hledger_conf::MAX_CONF_BYTES`: there is a file here, so a write
        // must not treat it as absent and replace it.
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => ConfTarget {
            writable: false,
            exists: true,
            ..absent(path, false)
        },
        // A symlink, a directory, a FIFO: present, and not something to write.
        Err(error) if error.is_not_regular_file() => ConfTarget {
            writable: false,
            exists: true,
            ..absent(path, false)
        },
        Err(_) => absent(path, false),
    }
}

impl ConfTarget {
    /// The `--alias` lines this file is missing, and the aliases that cannot
    /// become one — what a write of this file would add.
    ///
    /// The preview and the write both ask HERE, so the lines the screen offers
    /// are the lines the file gets. Two things make that true: it is this file
    /// (the journal's own) that is compared against, not the config in force,
    /// which may sit above the journal or in `$HOME` and is never written; and
    /// it is **every** alias the file declares, not the first
    /// [`hledger_conf::MAX_CONF_ALIASES`] an import is given, so a line past
    /// the cap is "already present" too.
    fn missing(&self, declared: &[aliases::Forwarded]) -> (Vec<String>, Vec<WireConfRefusal>) {
        conf_additions(
            declared,
            &hledger_conf::alias_arguments(&self.text, hledger_conf::IMPORT_COMMAND),
        )
    }
}

/// Where every `--alias` on an import's command line came from.
///
/// Two lists rather than one because the divergence notice needs to tell them
/// apart: `conf` is what a terminal would apply, and `merged` is what this import
/// is given. The difference between them is the divergence.
#[derive(Debug, Default, Clone)]
struct AliasArguments {
    /// From `hledger.conf`. Exactly what a plain command-line hledger applies.
    conf: Vec<String>,
    /// What this import is given: `conf`, then the journal's own aliases.
    merged: Vec<String>,
}

impl AliasArguments {
    /// Merge the two sources.
    ///
    /// **The config's aliases go first, and the order is the point.** `--alias`
    /// options compose left to right and the first one to match an account is the
    /// one that rewrites it, so putting the config first means that wherever the
    /// two disagree about an account, the config wins — and the config is what a
    /// terminal `hledger import` would have applied. Journal-first would make
    /// Ledgeline disagree with the command line in a *second*, opposite way,
    /// which is precisely the thing this feature exists to remove.
    fn merge(journal: Vec<String>, conf: Vec<String>) -> Self {
        let merged = conf
            .iter()
            .cloned()
            .chain(
                journal
                    .iter()
                    .filter(|argument| !conf.contains(argument))
                    .cloned(),
            )
            .collect();
        Self { conf, merged }
    }

    /// Is what a terminal would apply already everything this import applies?
    /// When so, no measurement is needed: the two command lines are equal.
    fn identical_to_conf(&self) -> bool {
        self.merged == self.conf
    }
}

// ===========================================================================
// Security layer 5: no absolute path is ever echoed
// ===========================================================================

// Done by `crate::redact::Redactor`, the one redactor shared with the edit and
// QuickBooks-journal paths.

// ===========================================================================
// hledger invocations
// ===========================================================================

/// The `501` a missing or too-old hledger produces.
///
/// Not a `500`: nothing broke. The server genuinely cannot perform this
/// operation, and `native.ts` maps a `501` to `NativeApiUnavailableError`, whose
/// `.message` is exactly the actionable banner the import's definition of done asks
/// for ("Missing / too-old hledger produces an actionable banner with a
/// path-setting control, never a stack trace").
///
/// It reuses [`AppError::EditingDisabled`] because that is this crate's `501`
/// and a new variant would mean editing `error.rs`, which is another lane's
/// file. The variant is named for the condition it was introduced for; the
/// status and the SPA's handling are what is being reused.
fn hledger_unavailable(error: &HledgerError) -> AppError {
    AppError::EditingDisabled(format!(
        "{error}. Ledgeline needs hledger {} or newer to import; set its path in Preferences if \
         it is installed somewhere unusual.",
        crate::hledger::MIN_HLEDGER
    ))
}

/// A resolved hledger, or the `501`.
pub(crate) fn resolve_hledger(dirs: &AppDirs) -> Result<Hledger, AppError> {
    crate::hledger::resolve(&prefs::load(dirs), dirs).map_err(|error| hledger_unavailable(&error))
}

/// Run an invocation, mapping a transport failure (spawn, timeout) to a `500`.
///
/// A NON-ZERO EXIT IS NOT AN ERROR HERE. hledger exits non-zero for a failed
/// check, a rules error and a balance assertion, all of which are answers this
/// module reports rather than failures it hides.
fn run(invocation: Invocation, what: &str) -> Result<Output, AppError> {
    invocation
        .run()
        .map_err(|error| AppError::Internal(format!("could not {what}: {error}")))
}

/// What one `hledger import` run is for.
///
/// **There is no variant that writes**, and that is the point of the type.
/// hledger never appends to a user's journal: it proposes (`--dry-run`),
/// Ledgeline appends that exact text through the journal's vault
/// ([`Vault::replace`], pinned to the bytes it read), and then hledger
/// is asked to record its own dedup state (`--catchup`). A third variant
/// spelling "and now actually write it" would put back the split between what
/// the preview showed and what landed — see [`run_commit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImportRun {
    /// `--dry-run`: the proposed entries on stdout, nothing on disk.
    Preview,
    /// `--catchup`: `.latest.NAME` recorded, nothing appended. Verified against
    /// hledger 1.52 — the journal is byte-identical afterwards, the state file
    /// is byte-identical to the one a real import writes (repeated same-date
    /// lines and all), and a following dry-run reports no new transactions.
    Catchup,
}

impl ImportRun {
    /// The one flag that distinguishes them.
    const fn flag(self) -> &'static str {
        match self {
            Self::Preview => "--dry-run",
            Self::Catchup => "--catchup",
        }
    }
}

/// `hledger [--alias=…]… -I -f JOURNAL import (--dry-run|--catchup) --rules RULES CSV`.
///
/// Every path is absolute, which is also what makes them safe as positional
/// arguments: an absolute path begins with `/` and can never be read as an
/// option, so no `--` terminator is needed to protect a statement named `-f`.
///
/// `--rules`, not `--rules-file`: the flag was renamed in hledger 1.40, which is
/// why [`MIN_HLEDGER`](crate::hledger::MIN_HLEDGER) is 1.40.
///
/// # Why `--ignore-assertions` is here, and must stay
///
/// **DO NOT REMOVE THIS FLAG TO "RESTORE SAFETY". It restores nothing.**
///
/// `import` is the one invocation that reads the *target file on its own*: one
/// `-f`, naming the fragment the new entries are appended to. A balance
/// assertion inside an included fragment is not a safety check we are choosing
/// to switch off — it is a check that is **structurally incapable of being
/// correct in that context**, because the balance it asserts accumulates
/// through files hledger was never asked to read. Evaluating it there produces
/// a false failure, not safety.
///
/// The split-year layout is the ordinary case, not an exotic one. `main.journal`
/// includes `2025/2025.journal` then `2026/2026.journal`, and the 2026 file opens
/// with a start-of-year assertion carrying 2025's closing balance. Verified
/// against hledger 1.52:
///
/// ```text
/// $ hledger -f main.journal check                      # the tree is fine
/// $ hledger -f 2026/2026.journal import --rules … bank.csv
/// hledger: Error: …/2026/2026.journal:3:31:
///   3 |     assets:bank:checking              $0 = $900.00
/// Balance assertion failed in assets:bank:checking
///   the asserted balance is:   $900.00
///   but the calculated balance is:   $0
/// ```
///
/// The import aborts on a journal that is correct. The place that assertion is
/// meaningful is the root, where it is still evaluated and still protects the
/// user — by `hledger check`, by every report Ledgeline renders, and by
/// [`verify_balance`] and [`check_assertion`], both of which read the **root**
/// for exactly this reason.
///
/// Two things the flag does *not* cost, both verified against 1.52 rather than
/// assumed:
///
/// * **Assertions a rules file GENERATES are still written, and still checked.**
///   A `balance` field emits `assets:bank:checking  $-20.00 = $880.00` into the
///   proposed entries, `-I` leaves that text exactly as it is, and it lands in
///   the journal to be checked at the root from then on. Deferred, not lost.
/// * **Nothing is being skipped that this invocation ever checked.** hledger does
///   not evaluate CSV-derived assertions during an import at all: importing a
///   `balance`-field CSV asserting `$880.00` into a journal holding `$100.00`
///   exits zero. The only assertions `-I` suppresses are the target fragment's
///   own — the ones that cannot hold when read in isolation.
///
/// # The run kind is a parameter, and that is the point
///
/// The preview, the dedup measurement, the alias measurements and the catch-up
/// share **one** argv builder, so there is no way for them to be given different
/// aliases or a different target. That matters more than it reads: a preview
/// that showed `assets:morganstanley:pw-roth-ira` while the commit wrote
/// `PW Roth IRA - 3077` would be a lie told immediately before the only
/// irreversible step on the screen. Making them agree by construction is
/// stronger than a test asserting that they do — though
/// `import_endpoints.rs::a_dry_run_and_a_commit_agree_on_aliased_accounts` also
/// asserts it, against the real binary.
///
/// It matters twice over now that the commit runs a **preview** and appends the
/// result itself: the bytes the user approved and the bytes that land come from
/// the same command line, differing only in the `--dry-run`/`--catchup` word.
fn import_invocation(
    hledger: &Hledger,
    journal: &Path,
    rules: &Path,
    csv: &Path,
    aliases: &[String],
    run: ImportRun,
) -> Invocation {
    hledger
        .invoke(alias_flags(aliases))
        // Before the subcommand, for the same reason `--no-conf` is: this is a
        // general option, and hledger's own parser reads them in order.
        .arg(IGNORE_ASSERTIONS)
        // Append entries as the rules wrote them, never hledger 2's inferred
        // gain legs and lot selections.
        .args(hledger.as_written())
        .args(["-f".as_ref(), journal.as_os_str()])
        .arg("import")
        .arg(run.flag())
        // hledger 2 re-aligns amounts at column 53; the appended entries keep
        // the layout 1.x wrote, and the user's file its look.
        .args(hledger.hledger1_layout())
        .arg("--rules")
        .arg(rules)
        .arg(csv)
        .timeout(IMPORT_TIMEOUT)
}

/// The bytes to append to a journal for `entries`, exactly as `hledger import`
/// would have appended them.
///
/// **Compared against the real thing, byte for byte** (hledger 1.52). A dry-run
/// writes its proposal to stdout as the transactions followed by a **blank
/// line**; a real import appends a leading `\n` and the same text with that
/// blank line removed:
///
/// ```text
/// stdout   "2026-02-01 A\n    …$-405\n\n2026-02-03 B\n    …$165.2\n\n"
/// appended "\n2026-02-01 A\n    …$-405\n\n2026-02-03 B\n    …$165.2\n"
/// ```
///
/// Note what hledger does *not* do: it does not check whether the file already
/// ends in a newline. A journal saved without a trailing newline gets the first
/// imported transaction on the line straight after the last posting — verified,
/// and still valid hledger, since a transaction begins at column 1. Reproducing
/// that exactly is deliberate: matching hledger's own output was the cheapest
/// way to be sure this change moved no bytes it was not asked to.
///
/// An empty proposal appends **nothing at all**, which is also what hledger does
/// with a statement holding no new rows.
///
/// Always `\n`-terminated: `entries` is hledger's stdout, already normalised to
/// `\n` by [`crate::hledger::Output::stdout_lossy`] (hledger.exe writes
/// `\r\n`). The commit converts the result to the journal's own terminator
/// ([`in_journal_terminator`]) as it appends.
fn appended_text(entries: &str) -> String {
    let body = entries.trim_end_matches('\n');
    if body.trim().is_empty() {
        String::new()
    } else {
        format!("\n{body}\n")
    }
}

/// `text` (LF-terminated) as bytes to append to the journal `before`: in
/// `before`'s dominant line terminator, so a CRLF journal — the norm for one
/// written by Windows tools — gains CRLF lines rather than a mixed-ending
/// block the next editor that normalises whitespace rewrites wholesale.
fn in_journal_terminator(before: &[u8], text: &str) -> String {
    ledgeline_core::edit::with_line_terminator(
        text,
        ledgeline_core::edit::dominant_line_terminator(before),
    )
}

/// The journal's aliases as hledger options, one `OsString` each.
///
/// # Why the joined `--alias=VALUE` spelling
///
/// The two-token form works — verified, even for a value beginning with `-` —
/// but one token cannot be misread as a flag boundary by any option parser,
/// present or future. It is the same instinct as the absolute-path rule above:
/// prefer the spelling that has no ambiguity to resolve.
///
/// The values are user text on their way to `argv`, so they are `OsString`s
/// handed to `Command::args` and **never** a shell string; there is no shell
/// anywhere in this codebase to quote for. `ledgeline_core::aliases::forward`
/// has already refused any alias carrying a control character or exceeding its
/// length caps, and bounded how many there may be.
pub(crate) fn alias_flags(aliases: &[String]) -> Vec<std::ffi::OsString> {
    aliases
        .iter()
        .map(|alias| std::ffi::OsString::from(format!("--alias={alias}")))
        .collect()
}

/// How many transactions `text` holds, as our own parser reads it.
///
/// This is what turns "hledger's stdout is re-parseable journal text" from a
/// claim into something the count depends on. `None` when it does not parse,
/// which is the caller's cue to fall back to hledger's own status line.
fn count_transactions(text: &str) -> Option<usize> {
    ledgeline_core::parse_journal(text, "proposed")
        .ok()
        .map(|journal| journal.transactions.len())
}

/// The integer in a status line like `would import 3 new transactions from …`.
///
/// The fallback for [`count_transactions`], and only the fallback: scraping a
/// human-readable line is precisely what the stdout/stderr split exists to avoid,
/// but reporting `0` for a successful import because our parser tripped over an
/// entry would be worse.
fn reported_count(stderr: &str, verb: &str) -> Option<usize> {
    stderr
        .lines()
        .find_map(|line| line.trim().strip_prefix(verb))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|token| token.parse().ok())
}

/// Verify a statement balance over **the whole journal tree + the proposed
/// entries**, as one journal.
///
/// # Why the ROOT and not the file being written
///
/// `root` is the journal Ledgeline was opened with — the one that `include`s
/// everything — and it is deliberately **not** the import's target. The two are
/// different journals and only one of them can answer this question.
///
/// A statement balance is a claim about an account, and an account's balance
/// accumulates across every file in the tree. In the split-year layout, with
/// `main.journal` including `2025/2025.journal` and `2026/2026.journal`, the
/// checking balance after a $5 coffee is $895.00 at the root and $-5.00 in the
/// 2026 fragment alone. Reading the target gave the user the second number and
/// told them their statement did not match — a silent wrong answer, and one
/// that also refused correct balances through [`check_assertion`].
///
/// `include <root>` + the proposed entries is exactly *what the tree will look
/// like once this import lands*, with no double counting: the proposed entries
/// are hledger's dry-run stdout, which by definition is not in the target yet,
/// and the target is reached through the root's own `include`. After the import
/// has been applied [`write_assertion`] passes an empty `proposed` for the same
/// reason — the entries are in the target by then, and the root sees them there.
///
/// **No `-I` here, and that is the point.** At the root an assertion is
/// evaluated in the context it was written for, so it is meaningful: a failure
/// is real information and answers `None` ("not known") below. Only
/// [`import_invocation`], which reads a fragment on its own, may disable them.
///
/// # Why this is not two `-f` flags
///
/// Balance ASSERTIONS do not aggregate across multiple `-f` files. This is a
/// silent wrong answer, not an error (fact 3 in `docs/development/imports-internals.md`),
/// re-verified against hledger 1.52 while building this:
///
/// ```text
/// $ hledger -f main.journal -f new.journal balance assets:bank:checking
/// Balance assertion failed … the asserted balance is: $930.00
///                            but the calculated balance is: $-20.00
///
/// $ printf 'include /abs/main.journal\n' | cat - new.journal | hledger -f- balance …
///              $930.00  assets:bank:checking
/// ```
///
/// The second file's assertions never saw the first file's balances. So
/// verification hands hledger **one** journal on stdin, through
/// [`Invocation::stdin`], and there is exactly one `-f` on the command line.
/// `tests/import_endpoints.rs` asserts the difference directly.
///
/// # Why an `include` line rather than the journal's bytes
///
/// The obvious concatenation is `cat journal proposed`. Taken literally
/// that breaks any journal with an `include` in it: a journal read from stdin
/// has no directory of its own, so hledger resolves relative includes against
/// the **process's working directory** — verified, and it fails with
/// `No files were matched by: sub/inc.journal`. `Invocation` deliberately offers
/// no way to set a working directory (a per-call `cwd` is one more thing a
/// subprocess invariant could be built around and then forgotten).
///
/// So the first line is `include <ABSOLUTE PATH>`, the other form
/// verified to give the correct combined balance (a wrapper of `include`
/// lines), delivered through the pipe
/// instead of a temp file. It is still one journal and still one `-f`, which is
/// the property fact 3 is about, and it is strictly more faithful: `Y`,
/// `apply account` and `commodity` scoping stay per-file exactly as they are when
/// hledger reads the journal normally.
fn verify_balance(
    hledger: &Hledger,
    root: &Path,
    proposed: &str,
    account: &str,
) -> Result<Option<String>, AppError> {
    let output = run(
        hledger
            .invoke(["-f", "-", "balance"])
            .arg(account)
            .args(["--no-total", "--flat", "-O", "csv"])
            .stdin(concatenated(root, proposed).into_bytes())
            .timeout(BALANCE_TIMEOUT),
        "compute the combined balance",
    )?;
    // A FAILED command and an empty result mean different things, and collapsing
    // them is how a reconciliation reports a confident `0.00` for a balance it
    // never computed. hledger exits non-zero here when an assertion inside the
    // combined journal fails — which is real information, not an absence — so
    // that case answers `None` ("not known"), while a query that simply matched
    // no account answers `Some("0")`, which is that account's true balance.
    Ok(output
        .success()
        .then(|| balance_from_csv(&output.stdout_lossy()).unwrap_or_else(|| "0".to_string())))
}

/// The single journal handed to hledger on stdin: the **root** journal by
/// absolute `include`, then the proposed entries. See [`verify_balance`].
///
/// The root is written as `dunce::simplified` spells it: on Windows the
/// canonical root is a `\\?\C:\…` verbatim path, which hledger would echo into
/// every diagnostic it prints about the tree.
fn concatenated(root: &Path, proposed: &str) -> String {
    format!(
        "include {}\n\n{proposed}\n",
        dunce::simplified(root).display()
    )
}

/// The balance out of `hledger balance -O csv` output.
///
/// CSV rather than the human table so nothing here is scraping prose, and
/// `--no-total` so the only rows are accounts. `None` when the query matched no
/// account at all, which is a real answer — "that account does not exist in the
/// combined journal" — and not the same as a balance of zero.
fn balance_from_csv(csv: &str) -> Option<String> {
    csv.lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .last()
        .and_then(|line| line.rsplit_once(','))
        .map(|(_, balance)| balance.trim().trim_matches('"').to_string())
}

/// A money string split into the **commodity that surrounds it** and the
/// numeral inside it: `$2,945.05`, `-1234.5`, `2945.05 USD`, `$-5.00`.
///
/// Deliberately narrow, and it **declines loudly rather than guessing**.
/// Anything it cannot read — a multi-commodity balance, a European decimal
/// comma we were not told about — yields `None`, which surfaces as
/// `difference: null` in a reconciliation and as a **refusal** to write a
/// balance assertion.
///
/// # Why the commodity is a field and not something to strip
///
/// An amount with no commodity is not an amount without a commodity: it is an
/// amount in the *empty* commodity. `assets:bank:checking  0 = 2949.80` asserts
/// 2949.80 of nothing, hledger computes 0 for it, and the assertion fails on
/// every later `hledger check`, a trap
/// arriving in our own output rather than in a user's rules file. So
/// [`Amount::has_commodity`] is a question this module has to be able to ask,
/// and [`Amount::wrap`] is how the commodity hledger itself reported is carried
/// onto the number the user typed. See [`assertion_lines`].
///
/// # The shape, and the trap it is shaped around
///
/// One numeric run, with a commodity that may lead or trail. The run is bounded
/// by the FIRST non-numeric character after it, and whatever follows may not
/// contain another digit, a `.` or a `,`.
///
/// That last condition is the whole reason this is not four lines. hledger
/// reports a two-commodity balance as `$10.00, 3 AAPL`, and stripping `,` as a
/// thousands separator turns it into `10.003` — a plausible, confidently wrong
/// number for an account holding two commodities, reported as if it were the
/// truth. A unit test pins it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Amount {
    /// Everything before the numeral with the sign removed: `$`, `€`, or empty.
    prefix: String,
    /// Everything after the numeral: ` USD`, or empty.
    suffix: String,
    negative: bool,
    /// The numeral as written, digit-group separators included.
    number: String,
}

impl Amount {
    /// The value, exactly. `None` only when the numeral overflows the engine's
    /// exact decimal.
    fn value(&self) -> Option<Dec> {
        // Group separators go only now, once the whole run is known to be one
        // number in the one notation `is_anglo_numeral` accepts.
        let digits: String = self.number.chars().filter(|c| *c != ',').collect();
        let value = Dec::parse(&digits, '.').ok()?;
        if self.negative {
            value.neg().ok()
        } else {
            Some(value)
        }
    }

    /// Does this amount name a commodity at all? `false` is the trap.
    fn has_commodity(&self) -> bool {
        !self.prefix.is_empty() || !self.suffix.is_empty()
    }

    /// `text` wrapped in THIS amount's commodity: `$` around `2945.05`.
    fn wrap(&self, text: &str) -> String {
        format!("{}{text}{}", self.prefix, self.suffix)
    }
}

/// One money string as an [`Amount`], or `None` when it is not one amount.
fn split_amount(text: &str) -> Option<Amount> {
    let text = text.trim();
    let first_digit = text.find(|c: char| c.is_ascii_digit())?;
    let (head, rest) = text.split_at(first_digit);
    // Everything before the first digit is the commodity and, possibly, the
    // sign. A `.` or `,` in there means this is not one amount.
    if head.contains(['.', ',']) || head.chars().filter(|c| *c == '-' || *c == '+').count() > 1 {
        return None;
    }

    let numeric = rest.len() - rest.trim_start_matches(is_numeric).len();
    let (number, tail) = rest.split_at(numeric);
    // A trailing commodity (` USD`) is fine; a second amount is not.
    if tail.chars().any(is_numeric) || !is_anglo_numeral(number) {
        return None;
    }
    Some(Amount {
        prefix: head.replace(['-', '+'], "").trim().to_string(),
        suffix: tail.to_string(),
        negative: head.contains('-'),
        number: number.to_string(),
    })
}

/// Part of a decimal numeral: a digit, a group separator, or a decimal mark.
fn is_numeric(c: char) -> bool {
    c.is_ascii_digit() || c == ',' || c == '.'
}

/// Is `number` a `.`-as-decimal-mark numeral with `,` thousands groups?
///
/// Two conditions, and each rules out one European spelling that would otherwise
/// be read as a different number entirely:
///
/// * **at most one `.`** — `1.234.567,89` is one and a half million euros, and
///   without this it reads as `1.23456789`;
/// * **every `,` introduces exactly three digits** — `1,23` is one euro
///   twenty-three, and without this it reads as one hundred and twenty-three.
///
/// Ledgeline does not know which notation a bank used, and the rules file's
/// `decimal-mark` is about the *statement*, not about what the user typed into
/// the balance field. Declining is the only honest answer.
fn is_anglo_numeral(number: &str) -> bool {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    !fraction.contains(['.', ','])
        && whole
            .split(',')
            .enumerate()
            .all(|(at, group)| (at == 0 || group.len() == 3) && !group.is_empty())
}

/// `value` as decimal text at exactly `places` fractional digits, padding with
/// zeros when it has fewer.
///
/// `Dec` has no `Display` — it is a wire type whose mantissa and scale are
/// carried verbatim — so the one place that needs human-readable money renders
/// it here.
///
/// The reconciliation renders both of its sides at one scale, so `2949.8` typed
/// into the form and `$2949.80` computed by hledger do not sit beside each other
/// looking like two different numbers. **Below [`MAX_RENDER_PLACES`] it never
/// truncates**: a `places` under the value's own scale keeps the value's,
/// because dropping a digit to make two numbers look alike is how a 5-cent gap
/// disappears from a screen.
///
/// # Total by construction
///
/// Both the requested `places` **and** the value's own scale are clamped to
/// [`MAX_RENDER_PLACES`], because both feed a `"0".repeat(…)`: either one left
/// as a bare `u32` turns a short request into a proportional allocation. That is
/// the defect `convert::ofx` was carrying, where a 345-byte statement rendered
/// to 20 MB, and this was the worse instance of it — two unbounded repeats
/// rather than one. The bound is the engine's single copy, shared with
/// `edit::render_dec` and `assertions::render_dec`; it is imported, never
/// restated.
///
/// Past the bound a render is a **different number**, which is the same trade
/// those two renderers make and the reason the clamp is documented rather than
/// silent. Nothing on this route can reach it today — every [`Dec`] here comes
/// from `Dec::parse`, which caps scale at `MAX_PARSE_PLACES` — but a renderer is
/// not entitled to assume its caller validated anything, and this one is called
/// with a scale derived from *two* values rather than one.
fn render_money_at(value: Dec, places: u32) -> String {
    let scale = value.places.min(MAX_RENDER_PLACES);
    let wanted = places.min(MAX_RENDER_PLACES);
    let pad = usize::try_from(wanted.saturating_sub(scale)).unwrap_or(0);
    let places = usize::try_from(scale.max(wanted)).unwrap_or(0);
    let digits = format!("{}{}", value.mantissa.unsigned_abs(), "0".repeat(pad));
    let padded = if digits.len() <= places {
        format!("{}{digits}", "0".repeat(places + 1 - digits.len()))
    } else {
        digits
    };
    let (whole, fraction) = padded.split_at(padded.len() - places);
    let sign = if value.mantissa < 0 { "-" } else { "" };
    if places == 0 {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

/// The reconciliation the UI shows: what the user said, what hledger computed,
/// and the gap — **all three in one representation**.
///
/// `computed: None` means hledger could not give us a number at all. That
/// reports an EMPTY string rather than `"0"` — a zero is a real balance and this
/// is the absence of one — and it never claims a match.
///
/// # Why one representation is a correctness requirement, not tidiness
///
/// These strings are rendered side by side ("your statement says X; the journal
/// plus these transactions computes to Y"). They used to be formatted
/// differently on each side: the user typed `2949.80`, hledger answered
/// `$2949.80`, and a screen showing both read as a mismatch at a glance while
/// `matches` said otherwise. A user who trusts their eyes over the badge then
/// re-types a balance that was already right.
///
/// So the commodity **hledger reported for the account** wins, is applied to
/// every field, and both numerals are rendered at the same scale. hledger's
/// rather than the user's because it is the journal's own, and it is the one a
/// balance assertion would be written in ([`assertion_lines`]) — echoing `USD`
/// back at a journal kept in `$` would be a prettier way of saying something
/// untrue. The user's own commodity is the fallback for a computed balance that
/// carries none, and a bare pair stays bare, which is right for a journal that
/// genuinely has no commodity.
///
/// When either side is not one amount — a multi-commodity balance, most likely —
/// both are reported **verbatim**, `difference` is `null` and no match is
/// claimed. There is no single commodity to render them in and no one number to
/// be off by, and inventing either is the wrong-answer class this whole function
/// is shaped around.
fn reconcile(statement: &str, computed: Option<String>) -> WireBalance {
    let verbatim = |computed: String| WireBalance {
        statement: statement.to_string(),
        computed,
        matches: false,
        difference: None,
    };
    let Some(computed) = computed else {
        return verbatim(String::new());
    };
    let (Some(typed), Some(reported)) = (split_amount(statement), split_amount(&computed)) else {
        return verbatim(computed);
    };
    let (Some(typed_value), Some(reported_value)) = (typed.value(), reported.value()) else {
        return verbatim(computed);
    };
    let Ok(difference) = typed_value.sub(reported_value) else {
        return verbatim(computed);
    };

    let commodity = if reported.has_commodity() {
        &reported
    } else {
        &typed
    };
    let places = typed_value.places.max(reported_value.places);
    WireBalance {
        statement: commodity.wrap(&render_money_at(typed_value, places)),
        computed: commodity.wrap(&render_money_at(reported_value, places)),
        matches: difference.is_zero(),
        difference: Some(commodity.wrap(&render_money_at(difference, places))),
    }
}

// ===========================================================================
// Handlers
// ===========================================================================

/// `GET /api/import/capabilities` — hledger, formats, target journals.
pub(crate) async fn capabilities(State(state): State<AppState>) -> Result<Response, AppError> {
    let editable = state.editing_enabled();
    let snapshot = state.snapshot();
    // Through `compute`: resolving hledger spawns a process, which is exactly
    // the blocking work the semaphore and the blocking pool exist for.
    let aliases = state.clone();
    let Json(body) = compute(move || {
        let prefs = prefs::load(state.app_dirs());
        let resolved = crate::hledger::resolve(&prefs, state.app_dirs());
        Ok(WireCapabilities {
            hledger: WireHledger::from(&resolved),
            formats: convert_formats(),
            journals: targets_of(&snapshot)
                .iter()
                .map(WireJournal::from)
                .collect(),
            // The same builder the alias editor uses, so the two screens cannot
            // disagree about what is in force — which would make the whole
            // point of showing it moot.
            aliases: crate::alias_api::capability_aliases(&aliases),
            editable,
        })
    })
    .await?;
    Ok(no_store(body))
}

/// Every format the New Transactions tab accepts, in the order the UI lists
/// them. Spelled from the engine's own names so the two cannot drift: the
/// statement formats, then the extensions only a whole-book import reads
/// (`.qif`, `.qmtf`), then Apple receipt email (`.eml`, `.mbox`; see
/// [`crate::import_mail`]).
fn convert_formats() -> Vec<&'static str> {
    SourceFormat::ALL
        .into_iter()
        .map(SourceFormat::as_str)
        .chain(book_import::EXTRA_EXTENSIONS)
        .chain(crate::import_mail::EXTENSIONS)
        .collect()
}

/// Is this upload a whole-book export (a QuickBooks Journal report, a QIF
/// file …), and if so its parse — [`book_import::detect_and_parse_with`],
/// with the QuickBooks workbook reader run in the sandboxed worker.
///
/// `Some(Err(..))` is a file unmistakably in one of those formats that could
/// not be read; it is refused by name rather than falling through to the CSV
/// rules screen.
fn detect_book(name: &str, bytes: &[u8]) -> Option<Result<QbJournal, AppError>> {
    book_import::detect_and_parse_with(name, bytes, |bytes| {
        workbook_sandbox::qb_detect(bytes).then(|| workbook_sandbox::qb_parse(bytes))
    })
    .map(|parsed| parsed.map_err(|error| AppError::BadRequest(error.to_string())))
}

/// How a message names an export from `source`: `QuickBooks Journal export`,
/// `QIF export`.
pub(crate) fn export_noun(source: ImportSource) -> String {
    match source {
        ImportSource::QuickBooks => "QuickBooks Journal export".to_string(),
        other => format!("{} export", other.label()),
    }
}

/// `POST /api/import/stage` — raw bytes plus `X-Ledgeline-Filename`.
///
/// The one upload primitive in the whole API. Size is capped by an axum
/// `DefaultBodyLimit` on **this route alone** (see `lib.rs`); the check repeated
/// below is not redundant — it is what bounds a caller that reaches this handler
/// some other way, and it is the layer that produces a sentence rather than a
/// bare `413`.
pub(crate) async fn stage(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    let name = bare_filename(&headers)?;
    let statement = statement_index(&headers)?;
    if body.len() > stage::MAX_UPLOAD_BYTES {
        return Err(AppError::BadRequest(format!(
            "this file is larger than the {} MiB import limit",
            stage::MAX_UPLOAD_BYTES / (1024 * 1024)
        )));
    }
    let Json(body) = compute(move || stage_upload(&state, &name, &body, statement)).await?;
    Ok(no_store(body))
}

/// [`STATEMENT_HEADER`], or `0` when it is absent.
fn statement_index(headers: &HeaderMap) -> Result<usize, AppError> {
    headers
        .get(HeaderName::from_static(STATEMENT_HEADER))
        .map_or(Ok(0), |value| {
            value
                .to_str()
                .ok()
                .and_then(|text| text.trim().parse::<usize>().ok())
                .ok_or_else(|| {
                    AppError::BadRequest(format!(
                        "{STATEMENT_HEADER} must be a statement number from this file's own list"
                    ))
                })
        })
}

/// The whole of `stage`, synchronously, on the blocking pool.
///
/// `statement` picks one statement of a multi-statement OFX (zero-based); see
/// [`STATEMENT_HEADER`].
fn stage_upload(
    state: &AppState,
    name: &str,
    bytes: &[u8],
    statement: usize,
) -> Result<WireStage, AppError> {
    // Apple receipt email becomes the receipt importer's CSV here, and from
    // then on is staged and ranked exactly like a CSV download. What it left
    // out rides along as one more note.
    let mut receipts;
    let mut mail_note = None;
    let is_mail = crate::import_mail::is_mail(name);
    let (name, bytes) = if is_mail {
        receipts = crate::import_mail::receipts_csv(name, bytes).map_err(AppError::BadRequest)?;
        mail_note = receipts.skipped.take().map(WireNote::from);
        (crate::import_mail::UPLOAD_NAME, receipts.csv.as_slice())
    } else {
        (name, bytes)
    };
    // A whole-book export (a QuickBooks Online "Journal"
    // report, a QIF file) cannot go through the `convert`/CSV-rules pipeline
    // at all (see `qb_journal`'s module docs), so it is detected and diverted
    // before `convert::detect` gets a look. Detection says yes on a damaged
    // export as well as a good one — see `qb_journal::detect`'s own docs on
    // why — so a truncated file is refused BY NAME here rather than falling
    // through to the CSV rules screen.
    if let Some(parsed) = detect_book(name, bytes) {
        return stage_qb_journal(state, name, parsed?);
    }
    let format = convert::detect(name, bytes).map_err(convert_error)?;
    let tabular = Arc::new(
        workbook_sandbox::convert_statement(format, bytes, statement).map_err(convert_error)?,
    );
    let csv = convert::to_csv(&tabular);
    let chosen = (!tabular.statements.is_empty()).then_some(tabular.statement_index);

    let (id, staged) = state
        .stages()
        .put(&csv, format, name, chosen)
        .map_err(|error| {
            AppError::Internal(format!("could not stage this upload: {}", error.kind()))
        })?;

    let ranked = rank_stage(state, &staged, &tabular);
    let candidates_revision = remember_ranking(&staged, &tabular, &ranked);
    let candidates = ranked.candidates;

    // One CSV per account: `.latest.NAME` is keyed to the CSV's name, so two
    // statements of one upload saved under one name would share a dedup marker,
    // and the account whose statement ends earlier would have rows dropped.
    let upload = chosen
        .and(account_hint(&tabular))
        .map_or_else(|| name.to_string(), |hint| per_account_name(name, hint));
    let defaults = defaults_for(state, &upload, candidates.first().map(|c| c.id.as_str()));

    Ok(WireStage {
        stage_id: id.as_str().to_string(),
        format: staged.format().as_str(),
        preview: preview_of(&tabular),
        statement: tabular.statement.as_ref().map(WireStatement::from),
        statements: tabular
            .statements
            .iter()
            .map(WireStatementChoice::from)
            .collect(),
        statement_index: tabular.statement_index,
        notes: tabular
            .notes
            .iter()
            // The receipts CSV is our own comma-separated file: nothing about
            // its delimiter was guessed.
            .filter(|note| !(is_mail && matches!(note, ConvertNote::DelimiterSniffed { .. })))
            .map(WireNote::from)
            .chain(mail_note)
            .collect(),
        candidates,
        candidates_revision: Some(candidates_revision),
        defaults,
    })
}

/// The statement's masked account number, when it gave one.
fn account_hint(tabular: &Tabular) -> Option<&str> {
    tabular
        .statement
        .as_ref()
        .and_then(|meta| meta.account_hint.as_deref())
}

/// `el.qbo` read for account `…7592` is `el-7592.qbo`: the name the CSV
/// destination default is derived from when one upload holds several accounts.
fn per_account_name(upload: &str, hint: &str) -> String {
    match upload.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}-{hint}.{ext}"),
        None => format!("{upload}-{hint}"),
    }
}

/// The whole-book branch of [`stage_upload`] (QuickBooks, and
/// QIF). `format` is the source's own (`quickbooks-journal`, `qif` …; see
/// `ImportSource::stage_format`), which is what routes the SPA to the
/// mapping panel.
///
/// Parses eagerly, exactly as the CSV branch converts eagerly — a stage
/// response has always meant "this upload was fully validated", and a
/// truncated export is refused HERE, by name, rather than staged and refused
/// later. The parsed [`ledgeline_core::qb_journal::QbJournal`] is kept (not
/// the raw bytes: nothing downstream ever re-parses them, since this pipeline
/// never shells out to hledger over this file) so the two follow-up routes
/// (`qb_journal_api::preview`/`commit`) do not re-parse it.
///
/// `preview`/`candidates`/`statement` are left at their empty defaults:
/// `qb_journal_api::preview` is the dedicated route for the parsed groups and
/// which accounts are unmapped — recomputed against the journal's CURRENT
/// aliases on every call, which a value cached here at upload time could not
/// be.
fn stage_qb_journal(
    state: &AppState,
    name: &str,
    parsed: QbJournal,
) -> Result<WireStage, AppError> {
    let format = parsed.source.stage_format();
    let (id, _staged) = state.qb_stages().put(parsed).ok_or_else(|| {
        AppError::Internal("the operating system's random source is unavailable".to_string())
    })?;

    Ok(WireStage {
        stage_id: id.as_str().to_string(),
        format,
        preview: WirePreview {
            header: None,
            rows: Vec::new(),
            row_count: 0,
            truncated: false,
        },
        statement: None,
        statements: Vec::new(),
        statement_index: 0,
        notes: Vec::new(),
        candidates: Vec::new(),
        candidates_revision: None,
        defaults: WireDefaults {
            // No CSV is ever written by this pipeline.
            csv_path: String::new(),
            upload_csv_path: String::new(),
            journal_id: defaults_for(state, name, None).journal_id,
        },
    })
}

/// A conversion failure as an HTTP error.
///
/// Every variant is a `400`: each describes the file the caller sent, and none
/// of them is something this server did wrong. `PdfNotSupported` reaches the user
/// as its own sentence rather than as a generic parse failure, which is the whole
/// reason `convert::detect` returns a `Result` instead of an `Option`.
fn convert_error(error: ConvertError) -> AppError {
    AppError::BadRequest(error.to_string())
}

/// The preview a stage response carries: bounded in rows, columns and cell size.
fn preview_of(tabular: &Tabular) -> WirePreview {
    WirePreview {
        header: tabular.header.as_ref().map(|row| clip_row(row)),
        rows: tabular
            .rows
            .iter()
            .take(PREVIEW_ROWS)
            .map(|row| clip_row(row))
            .collect(),
        row_count: tabular.rows.len(),
        truncated: tabular.truncated,
    }
}

/// One preview row, clipped in width and per cell.
fn clip_row(row: &[String]) -> Vec<String> {
    row.iter()
        .take(PREVIEW_COLUMNS)
        .map(|cell| cell.chars().take(PREVIEW_CELL_CHARS).collect())
        .collect()
}

/// Rank the candidate cards of `staged`, whose converted statement is `data`,
/// against the journal and the rules files as they are now: what staging does,
/// and what `POST /api/import/candidates` does again later.
///
/// Candidate scoring needs the journal's own directory to scan for rules
/// files. Without a journal there is nothing to score against — which is not
/// an error, just an empty list. Without a usable hledger the list is empty
/// too, but the rules files are still listed, so the revision agrees with
/// [`current_candidates_revision`] and a poll does not ask for a ranking it
/// cannot have.
fn rank_stage(state: &AppState, staged: &Stage, data: &Tabular) -> Ranked {
    let snapshot = state.snapshot();
    let Some(location) = snapshot.storage() else {
        return Ranked::default();
    };
    let Ok(hledger) = resolve_hledger(state.app_dirs()) else {
        return Ranked {
            listing: rules::rules_ids_in(location.vault(), location.main()),
            ..Ranked::default()
        };
    };
    // The same merged set the dry-run will use — both homes, config first — so a
    // candidate card's sample accounts are the accounts the import proposes. Two
    // different alias sets between the card and the preview would make the card
    // a lie about the very thing this feature exists to make visible.
    let aliases = AliasArguments::merge(
        aliases::arguments(&snapshot.journal),
        conf_in_force(&location, &state.app_dirs().hledger_conf)
            .map(|conf| conf.aliases)
            .unwrap_or_default(),
    )
    .merged;
    let hints = matching::NameHints::new(staged.upload_name(), account_hint(data));
    rank_candidates(&hledger, &location, staged, data, &aliases, &hints)
}

/// Keep what `ranked` was ranked from and over on the stage, so a later poll
/// can tell whether it is out of date and a later refresh can rank it again;
/// and answer its [`candidates_revision`].
fn remember_ranking(staged: &Stage, data: &Arc<Tabular>, ranked: &Ranked) -> String {
    staged.remember_cards(CardsInPlay {
        data: Arc::clone(data),
        files: ranked
            .candidates
            .iter()
            .zip(&ranked.files)
            .map(|(candidate, (rules, _))| (candidate.id.clone(), rules.clone()))
            .collect(),
    });
    let tokens: Vec<&str> = ranked
        .files
        .iter()
        .map(|(_, token)| token.as_str())
        .collect();
    candidates_revision(&ranked.listing, &ranked.candidates, &tokens)
}

/// A token over everything the candidate cards depend on in the rules files:
/// which rules files exist (`listing`, every id a scan finds, so a file made or
/// deleted since moves it), and each card's own
/// [`RulesPath::in_play_token`] (its bytes and its includes'). Opaque; compare
/// for equality only.
///
/// Not covered: an edit to a rules file that is NOT on a card. Covering it
/// would mean reading every rules file in the tree on every poll, and such a
/// file only matters if the edit makes it score where it did not before; the
/// header's Refresh ranks again unconditionally for that.
fn candidates_revision(listing: &[String], cards: &[WireCandidate], tokens: &[&str]) -> String {
    let ids: Vec<&str> = cards.iter().map(|card| card.id.as_str()).collect();
    candidates_revision_of(listing, &ids, tokens)
}

/// [`candidates_revision`] over plain ids, shared with the cheap check.
fn candidates_revision_of(listing: &[String], ids: &[&str], tokens: &[&str]) -> String {
    let mut digest: Vec<u8> = Vec::new();
    for id in listing {
        digest.extend_from_slice(id.as_bytes());
        digest.push(0);
    }
    digest.push(0xff);
    for (id, token) in ids.iter().zip(tokens) {
        digest.extend_from_slice(id.as_bytes());
        digest.push(0);
        digest.extend_from_slice(token.as_bytes());
        digest.push(0);
    }
    Fingerprint::of_bytes(&digest).token()
}

/// The [`candidates_revision`] of `staged`'s cards for the rules files as they
/// are NOW: one directory listing and a re-read of each card's rules files, no
/// hledger. `None` when no ranking has run for this stage.
fn current_candidates_revision(state: &AppState, staged: &Stage) -> Option<String> {
    let cards = staged.cards()?;
    let listing = state
        .snapshot()
        .storage()
        .map(|location| rules::rules_ids_in(location.vault(), location.main()))
        .unwrap_or_default();
    let ids: Vec<&str> = cards.files.iter().map(|(id, _)| id.as_str()).collect();
    let tokens: Vec<String> = cards
        .files
        .iter()
        .map(|(_, rules)| rules.in_play_token())
        .collect();
    let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
    Some(candidates_revision_of(&listing, &ids, &tokens))
}

/// What [`rank_candidates`] hands back: the cards, plus what their revision is
/// taken over.
#[derive(Default)]
struct Ranked {
    /// Best first.
    candidates: Vec<WireCandidate>,
    /// Every rules file id the scan found, sorted.
    listing: Vec<String>,
    /// For each of `candidates`, in the same order: its rules file and that
    /// file's [`RulesPath::in_play_token`], taken before hledger read it so an
    /// edit landing during the ranking leaves the token stale rather than the
    /// card silently newer than it.
    files: Vec<(RulesPath, String)>,
}

/// Score every plausible rules file against the staged data, best first.
///
/// Two stages, as `matching.rs` specifies. Stage 1 is pure and rejects the
/// obviously-wrong so stage 2 is cheap; stage 2 runs
/// `hledger print -f DATA --rules R -O json` on at most
/// [`MAX_SCORED_CANDIDATES`](matching::MAX_SCORED_CANDIDATES) survivors and
/// derives the signals from the JSON — `-O json` precisely so no human-readable
/// output is ever regex-scraped.
///
/// The pre-rank that decides *which* eight survivors get a subprocess is by
/// modification time, the same tie-break [`matching::rank`] applies afterwards:
/// a user with `checking-2024.csv.rules` and `checking-2025.csv.rules` is still
/// importing into the one they touched most recently.
fn rank_candidates(
    hledger: &Hledger,
    location: &JournalLocation,
    staged: &Stage,
    data: &Tabular,
    aliases: &[String],
    hints: &matching::NameHints,
) -> Ranked {
    let discovery = rules::discover_in(Arc::clone(location.vault()), location.main());
    // Each candidate's own `skip` is carried alongside its prefilter result,
    // because the file it is scored against has to be padded into ITS frame.
    // Scored against a header-on-line-1 CSV, a genuine `skip 3` file reads the
    // statement's tail and nothing else — which is not even a low score: it is a
    // clean 1.0 for correctly importing a third of the file, and a zero only
    // when nothing at all is left. See `convert::align_to_skip`.
    let mut survivors: Vec<(usize, matching::PrefilterPass, u32)> = discovery
        .files
        .iter()
        .take(MAX_PREFILTERED)
        .enumerate()
        .filter(|(_, found)| found.parsed)
        .filter_map(|(at, found)| {
            let text = found.path().read_text()?;
            let doc = RulesDoc::parse(&text);
            let skip = doc.settings().skip.map_or(0, |setting| setting.value);
            let pass = matching::prefilter(&doc, data)?;
            Some((at, pass, skip))
        })
        .collect();
    survivors.sort_by(|(a, ..), (b, ..)| {
        discovery.files[*b]
            .modified
            .cmp(&discovery.files[*a].modified)
            .then_with(|| discovery.files[*a].id.cmp(&discovery.files[*b].id))
    });

    let statement_currency = data
        .statement
        .as_ref()
        .and_then(|meta| meta.currency.clone());
    let mut rankings: Vec<(Ranking, CandidateExtras)> = survivors
        .into_iter()
        .take(matching::MAX_SCORED_CANDIDATES)
        .filter_map(|(at, pass, skip)| {
            let found = &discovery.files[at];
            let data = staged.aligned(skip).ok()?;
            let token = found.path().in_play_token();
            // hledger reads the rules file by its real path; a vault with
            // none has no candidates to score.
            let json = print_json(hledger, &data, &found.path().local_path()?, aliases)?;
            let expected = pass
                .expected_commodity
                .clone()
                .or_else(|| statement_currency.clone());
            let signals = matching::signals_from_hledger_json(&json, expected.as_deref())
                .ok()?
                .with_prefilter(&pass);
            Some((
                Ranking {
                    candidate: Candidate {
                        id: found.id.clone(),
                        label: found.label.clone(),
                        score: matching::score(&signals),
                        signals,
                    },
                    modified: found.modified,
                    affinity: hints.affinity(&found.id, found.account1.as_deref()),
                },
                CandidateExtras {
                    newest: newest_printed_date(&json),
                    sample: sample_from_json(&json),
                    account1: found.account1.clone(),
                    account2: found.account2.clone(),
                    rules: Some((found.path().clone(), token)),
                },
            ))
        })
        .collect();

    // `rank` sorts `[Ranking]`, so everything the wire carries that
    // `matching::Candidate` does not is held alongside and re-joined by id
    // afterwards rather than being threaded through the ranking type.
    let mut ordered: Vec<Ranking> = rankings
        .iter()
        .map(|(ranking, _)| ranking.clone())
        .collect();
    // Among equally good files of one family (`checking-2025.csv.rules`,
    // `checking-2026.csv.rules`), the statement's year decides — the same
    // order the Journal view's rules inference uses.
    let statement_date = rankings
        .iter()
        .filter_map(|(_, extras)| extras.newest.clone())
        .max();
    matching::rank_in_families(&mut ordered, statement_date.as_deref());
    let mut ranked = Ranked {
        listing: discovery.files.iter().map(|file| file.id.clone()).collect(),
        ..Ranked::default()
    };
    for ranking in ordered {
        let extras = rankings
            .iter_mut()
            .find(|(other, _)| other.candidate.id == ranking.candidate.id)
            .map(|(_, extras)| std::mem::take(extras))
            .unwrap_or_default();
        // Every scored candidate carries its file; the `else` is unreachable
        // and only keeps the two lists the same length.
        let Some(rules) = extras.rules else {
            continue;
        };
        ranked.files.push(rules);
        ranked.candidates.push(WireCandidate {
            id: ranking.candidate.id,
            label: ranking.candidate.label,
            score: score_value(ranking.candidate.score),
            signals: WireSignals::from(&ranking.candidate.signals),
            sample: extras.sample,
            account1: extras.account1,
            account2: extras.account2,
        });
    }
    ranked
}

/// What the wire carries about a candidate that `matching::Candidate` does not:
/// the sample transactions, and the rules file's own default accounts.
#[derive(Default)]
struct CandidateExtras {
    /// The newest transaction date the candidate read from the statement.
    newest: Option<String>,
    sample: Vec<WireProposed>,
    account1: Option<String>,
    account2: Option<String>,
    /// The candidate's rules file, and its in-play token as hledger read it.
    rules: Option<(RulesPath, String)>,
}

/// The newest `tdate` in `hledger print -O json` output.
fn newest_printed_date(json: &Value) -> Option<String> {
    json.as_array()?
        .iter()
        .filter_map(|txn| txn.get("tdate").and_then(Value::as_str))
        .max()
        .map(str::to_string)
}

/// A [`Score`] as the number the wire carries.
fn score_value(score: Score) -> f32 {
    score.value()
}

/// `hledger [--alias=…]… print -f DATA --rules RULES -O json`, parsed.
///
/// `None` on any failure — a rules file hledger refuses simply does not become a
/// candidate, which is the correct outcome and not something to report: the user
/// asked which of their rules files fits, not for a list of the ones that do not
/// parse.
///
/// The aliases go on here too, and the rule that puts them here is worth stating
/// once: **`--alias` goes on every invocation that reads the CSV, and on no
/// other.** This one reads the CSV, so a candidate's sample accounts are the
/// accounts the dry-run will propose. Without that the card would advertise
/// `PW Roth IRA - 3077` and the preview two sections below it would say
/// `assets:morganstanley:pw-roth-ira`, and the user would have to work out which
/// of the two was lying.
///
/// The invocations that do *not* get them are the balance ones
/// ([`verify_balance`], [`preflight_assertion`]). Those read a journal, and a
/// journal's accounts are already the names it was written with — hledger
/// applies the journal's own `alias` directives when it reads them, exactly as
/// it always has. Adding `--alias` there would apply the mapping a second time,
/// and a regex alias broad enough to match its own output would then rewrite an
/// account that was already correct.
///
/// # And no `--ignore-assertions`, unlike [`import_invocation`]
///
/// This reads the CSV and no journal at all, so there is no fragment here whose
/// assertions could be evaluated out of context. The only assertions in reach
/// would be ones the *rules file* generates from a `balance` field — and
/// hledger does not evaluate those when reading a CSV. Verified against 1.52: a
/// rules file whose `balance` column asserts `$880.00` prints
/// `assets:bank:checking  $-20.00 = $880.00` and exits **zero** from a running
/// total of `$-20.00`. There is nothing here for the flag to suppress, so it is
/// not passed; a candidate is never lost to an assertion.
fn print_json(hledger: &Hledger, data: &Path, rules: &Path, aliases: &[String]) -> Option<Value> {
    let output = print_invocation(hledger, data, rules, aliases)
        .args(["-O", "json"])
        .run()
        .ok()?;
    output
        .success()
        .then(|| serde_json::from_str(&output.stdout_lossy()).ok())
        .flatten()
}

/// `hledger [--alias=…]… print -f DATA --rules RULES`: the CSV read through
/// the rules file, with no `.latest` dedup and no journal — what candidate
/// scoring reads (with `-O json`), and the Journal view's rule preview
/// as journal text.
pub(crate) fn print_invocation(
    hledger: &Hledger,
    data: &Path,
    rules: &Path,
    aliases: &[String],
) -> Invocation {
    hledger
        .invoke(alias_flags(aliases))
        .args(hledger.as_written())
        .args(["print".as_ref(), "-f".as_ref(), data.as_os_str()])
        .arg("--rules")
        .arg(rules)
        .timeout(IMPORT_TIMEOUT)
}

/// The first couple of transactions out of `hledger print -O json`, flattened
/// for display.
fn sample_from_json(json: &Value) -> Vec<WireProposed> {
    /// Enough to recognise your own statement, few enough to render in a card.
    const SAMPLE_TXNS: usize = 2;
    json.as_array()
        .into_iter()
        .flatten()
        .take(SAMPLE_TXNS)
        .map(|txn| WireProposed {
            date: field(txn, "tdate"),
            description: field(txn, "tdescription"),
            postings: txn
                .get("tpostings")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|posting| field(posting, "paccount"))
                .collect(),
        })
        .collect()
}

/// One string field of an hledger JSON object, or the empty string.
fn field(node: &Value, name: &str) -> String {
    node.get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// [`journals::targets`] for a snapshot, judged in the journal's own vault —
/// or, for a journal with no backing storage at all, on the parsed paths alone.
fn targets_of(snapshot: &crate::Snapshot) -> Vec<JournalTarget> {
    snapshot.storage().map_or_else(
        || journals::targets(&snapshot.journal),
        |location| location.targets(&snapshot.journal),
    )
}

/// What the destination form starts out filled in with.
///
/// The CSV path follows the chosen rules file: `import/2026/bank.csv.rules`
/// defaults to `import/2026/bank.csv`, which is both the file that rules file
/// describes and the directory the user already keeps statements in. With no
/// candidate — or a rules file not named after a CSV — the upload's own name is
/// used at the journal's root, which is at least somewhere the user can see.
///
/// The journal defaults to the best-ranked writable target, which
/// [`journals::targets`] has already ordered by newest transaction date. No
/// filename is ever inspected; see that module.
fn defaults_for(state: &AppState, upload: &str, rules_id: Option<&str>) -> WireDefaults {
    let targets = targets_of(&state.snapshot());
    WireDefaults {
        csv_path: default_csv_path(upload, rules_id),
        upload_csv_path: upload_csv_path(upload, rules_id),
        journal_id: targets
            .iter()
            .find(|target| target.writable)
            .or_else(|| targets.first())
            .map(|target| target.id.clone()),
    }
}

/// The CSV-destination half of [`defaults_for`], pure so it can be tested as
/// itself rather than against a copy of its own rules restated in a test.
fn default_csv_path(upload: &str, rules_id: Option<&str>) -> String {
    rules_id
        .and_then(|id| id.strip_suffix(".rules"))
        .filter(|stem| ends_with_suffix(stem, ".csv"))
        .map_or_else(|| upload_csv_path(upload, rules_id), str::to_string)
}

/// The upload's own name as a CSV, in `rules_id`'s directory when there is one.
fn upload_csv_path(upload: &str, rules_id: Option<&str>) -> String {
    let stem = upload.rsplit_once('.').map_or(upload, |(stem, _)| stem);
    let directory = rules_id
        .and_then(|id| id.rsplit_once('/'))
        .map_or(String::new(), |(dir, _)| format!("{dir}/"));
    format!("{directory}{stem}.csv")
}

/// `POST /api/import/dry-run` — what would be imported, and what it costs.
pub(crate) async fn dry_run(
    State(state): State<AppState>,
    payload: Result<Json<WireDryRunRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let Json(body) = compute(move || run_dry_run(&state, &request)).await?;
    Ok(no_store(body))
}

/// `POST /api/import/rules-revision` — `{rulesRevision, candidatesRevision}`,
/// for the rules files as they are NOW.
///
/// - `rulesRevision` is the token [`WireProposal::rules_revision`] carries:
///   `null` when no `rulesId` was asked about, or no dry run of this stage has
///   read that rules file.
/// - `candidatesRevision` is the token the stage response (and
///   `POST /api/import/candidates`) carries for the candidate cards — see
///   [`candidates_revision`]. `null` for a stage with no cards ranked.
///
/// The import screen asks this on the journal's own poll cadence, and runs the
/// dry run again, or ranks the cards again, when an answer differs from the
/// one it holds. Rules files are not journal sources, so the journal's watcher
/// and generation never see an edit to one; this is that check for them. Cheap
/// by construction: it re-reads only the files the last dry run and the last
/// ranking resolved, lists the rules files' names (no file opened), runs no
/// hledger, and hands back hashes.
pub(crate) async fn rules_revision(
    State(state): State<AppState>,
    payload: Result<Json<WireRulesRevisionRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let Json(body) = compute(move || {
        let staged = resolve_stage(&state, &request.stage_id)?;
        Ok(WireRulesRevision {
            rules_revision: request
                .rules_id
                .as_deref()
                .and_then(|id| staged.rules_token(id)),
            candidates_revision: current_candidates_revision(&state, &staged),
        })
    })
    .await?;
    Ok(no_store(body))
}

/// The `rules-revision` body. `rulesId` is optional: a screen with no dry run
/// on it asks about the candidate cards alone.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireRulesRevisionRequest {
    stage_id: String,
    #[serde(default)]
    rules_id: Option<String>,
}

/// The `rules-revision` answer.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRulesRevision {
    rules_revision: Option<String>,
    candidates_revision: Option<String>,
}

/// `POST /api/import/candidates` — `{stageId, since?}`: the stage's candidate
/// cards ranked again against the rules files as they are now, in the stage
/// response's own `candidates` shape, with their new `candidatesRevision`.
///
/// Ranking runs hledger once per surviving rules file (up to
/// [`matching::MAX_SCORED_CANDIDATES`]), so a caller that holds a revision
/// passes it as `since`: when the cards' rules files still read the same, the
/// answer is `candidates: null` and nothing is ranked. Without `since` (the
/// header's Refresh) the cards are always ranked again.
///
/// Ranks again from the statement staging converted, kept on the stage; the
/// upload's form, defaults and dry run are not touched. The cards come back
/// best first, exactly as staging orders them: keeping the user's order and
/// selection steady is the screen's business.
pub(crate) async fn candidates(
    State(state): State<AppState>,
    payload: Result<Json<WireCandidatesRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let Json(body) = compute(move || {
        let staged = resolve_stage(&state, &request.stage_id)?;
        let Some(cards) = staged.cards() else {
            return Err(AppError::BadRequest(format!(
                "{} has no rule-file candidates to refresh; drop the file again",
                quoted(&request.stage_id)
            )));
        };
        if let Some(since) = request.since.as_deref()
            && current_candidates_revision(&state, &staged).as_deref() == Some(since)
        {
            return Ok(WireCandidates {
                candidates: None,
                candidates_revision: since.to_string(),
            });
        }
        let ranked = rank_stage(&state, &staged, &cards.data);
        let candidates_revision = remember_ranking(&staged, &cards.data, &ranked);
        Ok(WireCandidates {
            candidates: Some(ranked.candidates),
            candidates_revision,
        })
    })
    .await?;
    Ok(no_store(body))
}

/// The `candidates` body.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireCandidatesRequest {
    stage_id: String,
    /// The `candidatesRevision` the caller holds; see [`candidates`].
    #[serde(default)]
    since: Option<String>,
}

/// The `candidates` answer: `candidates` is `null` when `since` was still
/// current and nothing was ranked.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCandidates {
    candidates: Option<Vec<WireCandidate>>,
    candidates_revision: String,
}

/// `POST /api/import/rule-preview` — what one candidate rule would do to this
/// import: how many rows its matchers select, how many of those
/// another rule had already categorised, and the rows whose generated text it
/// changes.
///
/// The rule is appended to a TEMPORARY copy of the rules file — rendered by
/// the rules model, never by hand — and the dry run is repeated with it, so
/// the answer is hledger's own. Nothing the user owns is written.
///
/// # Cost
///
/// Three `hledger import --dry-run`s — the file as it is, with the rule, and
/// with a probe that shows which rows the rule's matchers select — run in
/// parallel, so a preview costs about one dry run's wall time (tens of
/// milliseconds on the fixtures). It cannot be cancelled once started; the
/// client debounces it and drops a superseded answer, and each preview gets
/// its own run directory, so overlapping ones cannot disturb each other.
pub(crate) async fn rule_preview(
    State(state): State<AppState>,
    payload: Result<Json<WireRulePreviewRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let Json(body) = compute(move || run_rule_preview(&state, &request)).await?;
    Ok(no_store(body))
}

/// The whole of `rule-preview`, synchronously.
fn run_rule_preview(
    state: &AppState,
    request: &WireRulePreviewRequest,
) -> Result<WireRulePreview, AppError> {
    let plan = Plan::resolve(
        state,
        &WireDryRunRequest {
            stage_id: request.stage_id.clone(),
            rules_id: request.rules_id.clone(),
            csv_path: request.csv_path.clone(),
            journal_id: request.journal_id.clone(),
            balance: None,
            balance_account: None,
            overrides: Vec::new(),
        },
    )?;
    if import_review::has_include(&plan.rules_doc) {
        return Ok(WireRulePreview::Failed(include_refusal(&request.rules_id)));
    }
    let (candidate, probe) = import_review::preview_rules(&plan.rules_doc, &request.rule)?;
    let slot = plan.staged.preview_slot();
    let previewed = preview_in(state, &plan, &slot, &candidate, &probe, &request.rules_id);
    plan.staged.discard(&slot);
    previewed
}

/// A rule preview's answer for a rules file that `include`s another: not
/// previewed, because the temporary copy would resolve the include from the
/// wrong directory. Shared with the Journal view's preview.
pub(crate) fn include_refusal(rules_id: &str) -> WireDryRunFailed {
    WireDryRunFailed {
        ok: false,
        stderr: format!(
            "{} includes another rules file, so a rule cannot be tried on a copy of it",
            quoted(rules_id)
        ),
    }
}

/// Run a rule preview's three hledger invocations in parallel — the rules file
/// as it is, with the candidate rule, and with the probe, in that order — and
/// return their stdout, or hledger's refusal (stderr through `redactor`) as
/// the preview's answer. `invoke` builds the invocation for one rules file.
/// Shared by the import's preview and the Journal view's.
pub(crate) fn run_previews<F>(
    rules: [&Path; 3],
    invoke: F,
    redactor: &Redactor,
) -> Result<Result<[String; 3], WireDryRunFailed>, AppError>
where
    F: Fn(&Path) -> Invocation + Sync,
{
    let outputs: Vec<Result<Output, AppError>> = std::thread::scope(|scope| {
        let runs: Vec<_> = rules
            .iter()
            .map(|rules| {
                let invoke = &invoke;
                scope.spawn(move || run(invoke(rules), "try a rule"))
            })
            .collect();
        runs.into_iter()
            .map(|run| {
                run.join().unwrap_or_else(|_| {
                    Err(AppError::Internal(
                        "a rule preview run panicked".to_string(),
                    ))
                })
            })
            .collect()
    });
    let mut proposals = Vec::with_capacity(outputs.len());
    for output in outputs {
        let output = output?;
        if !output.success() {
            return Ok(Err(WireDryRunFailed {
                ok: false,
                stderr: redactor.apply(&output.stderr_lossy()),
            }));
        }
        proposals.push(output.stdout_lossy());
    }
    let [before, after, probe]: [String; 3] = proposals
        .try_into()
        .map_err(|_| AppError::Internal("a rule preview lost a run".to_string()))?;
    Ok(Ok([before, after, probe]))
}

/// Run the three previews of [`rule_preview`] in the run directory `slot`.
fn preview_in(
    state: &AppState,
    plan: &Plan,
    slot: &str,
    candidate: &str,
    probe: &str,
    rules_id: &str,
) -> Result<WireRulePreview, AppError> {
    let (latest_vault, latest_dir) = plan.latest_dir();
    let csv = plan
        .staged
        .materialize(
            slot,
            &plan.csv_name,
            Some((latest_vault, &latest_dir)),
            plan.skip,
        )
        .map_err(stage_failed)?;
    let dir = csv
        .parent()
        .ok_or_else(|| AppError::Internal("a staged copy has no directory".to_string()))?;
    let candidate_path = dir.join("candidate.rules");
    let probe_path = dir.join("probe.rules");
    for (path, text) in [(&candidate_path, candidate), (&probe_path, probe)] {
        std::fs::write(path, text).map_err(stage_failed)?;
    }
    // hledger names the rules file it is reading in its complaints; every copy
    // is reported as the file the user chose.
    let redactor = plan
        .redactor
        .clone()
        .hide(&candidate_path, rules_id)
        .hide(&probe_path, rules_id);

    let rules = [plan.rules.as_path(), &candidate_path, &probe_path];
    let proposals = match run_previews(
        rules,
        |rules| {
            import_invocation(
                &plan.hledger,
                &plan.target,
                rules,
                &csv,
                &plan.aliases.merged,
                ImportRun::Preview,
            )
        },
        &redactor,
    )? {
        Ok(proposals) => proposals,
        Err(failed) => return Ok(WireRulePreview::Failed(failed)),
    };

    // The rows THIS import would write, as the dry run counts them: what the
    // journal already holds by id taken out.
    let snapshot = state.snapshot();
    let index = reimport::build_index(&snapshot.journal, reimport::ID_TAG);
    let importable = |proposal: &str| -> Result<(String, ledgeline_core::Journal), String> {
        let parsed = ledgeline_core::parse_journal(proposal, "proposed")
            .map_err(|error| error.to_string())?;
        let kept = reimport::retain_new(proposal, &parsed.transactions, &index, reimport::ID_TAG)
            .into_owned();
        let parsed =
            ledgeline_core::parse_journal(&kept, "proposed").map_err(|error| error.to_string())?;
        Ok((kept, parsed))
    };
    let [before, after, probed] =
        [&proposals[0], &proposals[1], &proposals[2]].map(|p| importable(p));
    // hledger accepted the rule, but what it wrote is something our parser
    // refuses — most often a value the rule assigns (an amount, a date). That
    // is the user's rule to fix, so it is a failed preview that says why, not
    // a server error.
    let (before, after, (_, probed)) = match (before, after, probed) {
        (Ok(before), Ok(after), Ok(probed)) => (before, after, probed),
        (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
            return Ok(WireRulePreview::Failed(unreadable_preview(
                &redactor.apply(&error),
            )));
        }
    };
    let classes = snapshot.view.classes(&snapshot.journal);
    Ok(import_review::compare_runs(
        (&before.0, &before.1),
        (&after.0, &after.1),
        &probed,
        &classes,
    )
    .map_or_else(
        || {
            WireRulePreview::Failed(WireDryRunFailed {
                ok: false,
                stderr: "that rule changes which rows this import holds, so it cannot be \
                         previewed row by row"
                    .to_string(),
            })
        },
        WireRulePreview::Previewed,
    ))
}

/// A rule preview whose output hledger wrote but our parser refuses: the
/// failed shape, carrying the parser's (already redacted) complaint so the user
/// can see which value of their rule to fix.
pub(crate) fn unreadable_preview(error: &str) -> WireDryRunFailed {
    WireDryRunFailed {
        ok: false,
        stderr: format!(
            "hledger accepted this rule, but what it produced could not be read back: {error}"
        ),
    }
}

/// Both homes an account alias can live in — the `hledger.conf` in force and
/// the journal's own `alias` directives — and the `--alias` arguments they
/// give an invocation that reads a CSV. See [`AliasArguments::merge`] for why
/// the config's come first.
fn alias_sources(
    state: &AppState,
    location: &JournalLocation,
) -> (Option<ConfInForce>, Vec<aliases::Forwarded>, AliasArguments) {
    let conf = conf_in_force(location, &state.app_dirs().hledger_conf);
    let declared = aliases::forward(&state.snapshot().journal);
    let arguments = AliasArguments::merge(
        declared
            .iter()
            .filter_map(|alias| alias.argument().map(str::to_string))
            .collect(),
        conf.as_ref()
            .map(|conf| conf.aliases.clone())
            .unwrap_or_default(),
    );
    (conf, declared, arguments)
}

/// The `--alias` arguments every invocation that reads a CSV gets, for a
/// caller outside the import's [`Plan`] (the Journal view's rule preview).
pub(crate) fn csv_aliases(state: &AppState, location: &JournalLocation) -> Vec<String> {
    alias_sources(state, location).2.merged
}

/// Everything a dry-run and a commit both have to resolve, resolved once.
///
/// # Two journals, and neither may be called `journal`
///
/// This type used to hold one field named `journal`, meaning the file being
/// written to, while most of what read it wanted the *other* journal — and that
/// single overloaded name is precisely how the balance verification came to
/// reckon against a fragment. So the two are named for the jobs they do and
/// neither gets the bare word:
///
/// * [`target`](Self::target) — the file this import WRITES to. Appending is the
///   only thing it is for.
/// * [`root_journal`](Self::root_journal) — the file the tree is RECKONED
///   AGAINST: the journal Ledgeline was opened with, which `include`s the target
///   and everything else. Every balance question goes here.
///
/// A field named `journal` would be a question ("which one?") answered by
/// whoever typed the next line fastest. There is no such field on purpose;
/// resist adding one back.
///
/// # Two spellings of every file
///
/// Each file this plan touches is held twice: as a [`VaultPath`] in
/// [`location`](Self::location)'s vault, which is how it is **read and written**,
/// and as the real path `hledger` is handed (`target`, `rules`,
/// `destination`, `root_journal`, `root_dir`). The real paths exist only because
/// the subprocess needs them; a vault with no local path cannot import at all
/// ([`native`]), and says so.
struct Plan {
    hledger: Hledger,
    staged: std::sync::Arc<Stage>,
    /// The open journal's storage, from the same snapshot every handle was
    /// resolved against.
    location: Arc<JournalLocation>,
    /// [`target`](Self::target) in the vault: what the journal append and its
    /// roll-back, the assertion and the status flips read and write.
    target_path: VaultPath,
    /// [`destination`](Self::destination) in the vault: where the CSV is
    /// written, and the directory whose `.latest.NAME` is consulted.
    destination_path: VaultPath,
    /// The file this import appends to — the WRITE destination, and nothing
    /// else. It is a fragment of a larger journal in every layout but the
    /// single-file one, so it is never the thing to compute a balance over.
    target: PathBuf,
    /// The journal Ledgeline was opened with: the root of the `include` tree the
    /// target is part of. This is what balances and assertions are reckoned
    /// against — see [`verify_balance`].
    root_journal: PathBuf,
    rules: PathBuf,
    /// The chosen rules file, as discovery handed it back: what
    /// [`RulesPath::in_play_token`] is taken from.
    rules_file: RulesPath,
    /// The chosen rules file's own `skip`, read from the file at resolve time.
    ///
    /// It is a number the user wrote against their **raw download**, and the
    /// conversion moved the header out from under it, so every copy of the CSV
    /// hledger reads on this plan is padded back into that frame —
    /// [`convert::align_to_skip`] argues why, and why the alternative is a
    /// silent import of nothing. Resolved once, here, for the same reason
    /// [`aliases`](Self::aliases) is: the dry-run and the commit must not be
    /// able to disagree about it.
    skip: u32,
    /// The chosen rules file as it was read at resolve time: the source of
    /// [`skip`](Self::skip), of the rule-file suggestions, of the `fields` list the rule builder scopes a matcher by, and of
    /// the document a rule preview appends to.
    rules_doc: RulesDoc,
    destination: PathBuf,
    /// The destination's bare file name — what the staged copy is named, and what
    /// `.latest.NAME` is keyed to.
    csv_name: String,
    /// Every `--alias` this import gets, and where each came from.
    ///
    /// Resolved once, here, so the dry-run and the commit cannot be handed
    /// different sets — see [`import_invocation`].
    aliases: AliasArguments,
    /// Every `alias` the journal declares, forwarded or refused — the input the
    /// one-click config fix is computed from. Kept beside the arguments because
    /// writing a config line needs the pattern and replacement apart, which an
    /// assembled `OLD=NEW` argument has already joined.
    declared: Vec<aliases::Forwarded>,
    /// The `hledger.conf` in force at or above the journal's own directory,
    /// up to the vault root.
    conf: Option<ConfInForce>,
    redactor: Redactor,
}

impl Plan {
    /// Resolve every handle in `request`, in the order that puts the cheapest
    /// refusals first.
    fn resolve(state: &AppState, request: &WireDryRunRequest) -> Result<Self, AppError> {
        let staged = resolve_stage(state, &request.stage_id)?;
        // The journal this server was opened with. It is the root of the
        // `include` tree — `journals::targets` flags it `is_root` — so it is
        // both the directory anchor and, as a file, the thing every balance is
        // reckoned against. Two different uses, two named fields below.
        let location = books(state, "rules file", &request.rules_id)?;
        let root_journal = native(&location, location.main())?;
        let root_dir = native(&location, &location.root_dir())?;
        let (target_path, _) = resolve_journal(state, &location, &request.journal_id)?;
        let target = native(&location, &target_path)?;
        let rules_file = resolve_rules(
            &rules::discover_in(Arc::clone(location.vault()), location.main()),
            &request.rules_id,
        )?;
        let rules = rules_file
            .local_path()
            .ok_or_else(|| crate::location::no_local_path("importing a statement"))?;
        // Read ONCE: the skip and the document describe the same bytes. `skip` is first-one-wins, which `RulesDoc::settings`
        // already knows. An unreadable file (or one past the scan's size cap,
        // which `read_text` re-applies) reads as empty: skip 0, no padding —
        // and the import fails on hledger's terms a moment later.
        let rules_text = rules_file.read_text().unwrap_or_default();
        let rules_doc = RulesDoc::parse(&rules_text);
        let skip = rules_doc.settings().skip.map_or(0, |setting| setting.value);
        let destination_path = resolve_destination(&location, &request.csv_path)?;
        let destination = native(&location, &destination_path)?;
        let csv_name = destination_path
            .file_name()
            .map(str::to_string)
            .ok_or_else(|| unresolved("CSV destination", &request.csv_path))?;
        // Sequencing rule 1, second half. Resolved here for the reason `skip`
        // and `aliases` are: the dry-run and the commit must not be able to
        // disagree about whether the dedup state applies.
        refuse_unusable_dedup_state(&location, &destination_path, &csv_name, &request.csv_path)?;
        let hledger = resolve_hledger(state.app_dirs())?;
        // Both homes an account alias can live in — see `AliasArguments::merge`
        // for why the config's come first.
        let (conf, declared, aliases) = alias_sources(state, &location);

        let redactor = Redactor::default()
            // hledger echoes its own argv[0] in a usage dump — which is what an
            // unrecognised flag produces — and under Nix that is a store path.
            .hide(hledger.path(), "hledger")
            .hide(&target, &request.journal_id)
            .hide(&rules, &request.rules_id)
            .hide(&destination, &request.csv_path)
            // Covers `root_journal` too: it lives in this directory, and the
            // balance verifications put its absolute path into hledger's stdin,
            // so hledger's own diagnostics quote it back.
            .hide_prefix(&root_dir)
            .hide_prefix(&state.app_dirs().temp_dir);
        Ok(Self {
            hledger,
            staged,
            location,
            target_path,
            destination_path,
            target,
            root_journal,
            rules,
            rules_file,
            skip,
            rules_doc,
            destination,
            csv_name,
            aliases,
            declared,
            conf,
            redactor,
        })
    }

    /// The destination's directory in the vault — where `.latest.NAME` lives —
    /// with the vault to read it through.
    fn latest_dir(&self) -> (&dyn Vault, VaultPath) {
        (
            &**self.location.vault(),
            self.destination_path.parent().unwrap_or_default(),
        )
    }

    /// The key the parsed journal records the target under
    /// (`Transaction::source_file`) — what a transaction is matched against to
    /// ask "is it in the file this import writes?".
    fn target_key(&self) -> PathBuf {
        self.location.key(&self.target_path)
    }

    /// The root journal's own handle, relative to the journal's own directory.
    ///
    /// It is by construction a file IN that directory (the directory is defined
    /// as its parent), so the handle is its file name — the same string
    /// [`journals::targets`] derives for it. Only [`cli_argv`] needs it, to
    /// decide whether `--root-journal` has to be said at all.
    fn root_journal_id(&self) -> Option<&str> {
        self.root_journal.file_name().and_then(|name| name.to_str())
    }
}

/// The whole of `dry-run`, synchronously.
fn run_dry_run(state: &AppState, request: &WireDryRunRequest) -> Result<WireDryRun, AppError> {
    let plan = Plan::resolve(state, request)?;
    // Before hledger reads the rules, so an edit landing during the run makes
    // this token stale rather than the preview silently newer than it.
    let rules_revision = plan.rules_file.in_play_token();
    plan.staged
        .remember_rules(&request.rules_id, &plan.rules_file);
    let (latest_vault, latest_dir) = plan.latest_dir();
    let staged = plan
        .staged
        .run(
            RUN_WITH_LATEST,
            &plan.csv_name,
            Some((latest_vault, &latest_dir)),
            plan.skip,
        )
        .map_err(stage_failed)?;

    let output = run(
        import_invocation(
            &plan.hledger,
            &plan.target,
            &plan.rules,
            &staged,
            &plan.aliases.merged,
            ImportRun::Preview,
        ),
        "run the import preview",
    )?;
    if !output.success() {
        return Ok(WireDryRun::Failed(WireDryRunRefused {
            failed: WireDryRunFailed {
                ok: false,
                stderr: plan.redactor.apply(&output.stderr_lossy()),
            },
            rules_revision,
        }));
    }

    // hledger's own proposal, verbatim — and therefore literally the bytes
    // `commit` will append. Nothing re-renders it in between; see `run_commit`,
    // and `docs/development/imports-internals.md` § "Commodity style" for why re-printing it under the
    // tree's `commodity` directives is deliberately NOT done.
    let proposal = output.stdout_lossy();
    let status = output.stderr_lossy();

    // One extra `--dry-run`, and only when the destination carries a `.latest`.
    // Two things read it: what dedup would drop, and — when the rules file names
    // a row id — what those dropped rows actually ARE.
    let bare = bare_proposal(&plan)?;
    let outcome = reconcile_ids(state, &plan, &proposal, bare.as_ref());
    let ids = outcome.matched();
    // What hledger proposed BEFORE the id match took anything out: the
    // baseline `.latest`'s own skips are measured against.
    let proposed_count = count_transactions(&proposal)
        .or_else(|| reported_count(&status, "would import"))
        .unwrap_or(0);
    // `entries` is what the commit appends, so it is what the preview shows: a
    // row the journal demonstrably already holds is taken out of both, together.
    // With no id in the rules file `ids` is `None` and this is `proposal` itself.
    let (entries, count) = match ids {
        Some(ids) => (ids.entries.as_str(), ids.count),
        None => (proposal.as_str(), proposed_count),
    };
    // The review edits, applied to what hledger just proposed —
    // and from here on THIS is the proposal: the balance, the preview text and
    // the rows all read it, so what the screen shows is what a commit with the
    // same overrides appends.
    let reviewed = reviewed(state, entries, count, &request.overrides)?;
    let entries = reviewed.text.as_str();
    let count = reviewed.count;

    let balance = request
        .balance
        .as_deref()
        .map(|statement| {
            let statement = plain_field(statement, "statement balance")?;
            let account = request
                .balance_account
                .as_deref()
                .map(|account| argument_field(account, "balance account"))
                .transpose()?
                .ok_or_else(|| {
                    AppError::BadRequest(
                        "a statement balance needs the account it is a balance OF".to_string(),
                    )
                })?;
            // The ROOT, not the file being written: the balance the user is
            // reconciling against their statement is the tree's, and in a split
            // layout the target holds only part of it. See `verify_balance`.
            let computed = verify_balance(&plan.hledger, &plan.root_journal, entries, &account)?;
            Ok::<_, AppError>(reconcile(&statement, computed))
        })
        .transpose()?;

    // The choices this REQUEST carries and no others: a dry-run has not been
    // asked whether to sort or to write an assertion, so the command it
    // advertises is the plain import it is previewing.
    let cli = CliRun {
        input: plan.staged.upload_name(),
        statement: plan.staged.statement(),
        plan: request,
        root_journal: plan
            .root_journal_id()
            .filter(|id| id != &request.journal_id),
        write_assertion: false,
        sort: false,
        dry_run: false,
        reviewed_edits: request.overrides.len(),
    };
    Ok(WireDryRun::Proposed(Box::new(WireProposal {
        ok: true,
        entries: plan.redactor.apply(entries),
        count,
        status: plan.redactor.apply(&status),
        skipped: skipped_by_dedup(
            proposed_count,
            ids.map_or(0, |ids| ids.held_behind_latest),
            bare.as_ref(),
        ),
        balance,
        // The UNFILTERED proposal, deliberately. This measures the aliases by
        // diffing two runs posting-for-posting, and both baselines are whole
        // proposals; handing it a filtered one would be a shape mismatch and the
        // renames would silently vanish. What an alias rewrites is a property of
        // the rules file, not of which rows are new.
        aliases: alias_effect(&plan, &staged, &proposal)?,
        cli_command: cli_invocation(&cli),
        // `applied: false` throughout: a dry-run previews and writes nothing,
        // the same rule every other field on this screen follows.
        id_matches: ids.map(|ids| ids.wire(&plan.redactor, false)),
        id_matching_unavailable: outcome
            .unavailable()
            .map(|reason| plan.redactor.apply(reason)),
        review_unavailable: reviewed
            .unavailable
            .as_deref()
            .map(|reason| plan.redactor.apply(reason)),
        txns: reviewed.staged.as_ref().map_or_else(Vec::new, |staged| {
            import_review::wire_txns(
                &state.snapshot(),
                staged,
                Some(&plan.rules_doc),
                StagedPlace::Csv,
            )
        }),
        records: records_for(&plan, &staged, reviewed.staged.as_ref()),
        overrides: request.overrides.len(),
        cli_note: cli_note(cli.reviewed_edits),
        rules_revision,
    })))
}

/// An import's proposal with a request's review overrides applied:
/// the text to show and append, how many transactions it holds, and the
/// staged editor the rows are read from.
struct Reviewed {
    /// `None` only when our parser cannot read hledger's proposal, which leaves
    /// nothing to review — and is refused outright if there were overrides.
    staged: Option<StagedText>,
    text: String,
    count: usize,
    /// Why `staged` is `None`: our parser's error reading the proposal, which
    /// a preview reports instead of showing an empty review queue.
    unavailable: Option<String>,
}

/// Apply `overrides` to `entries` (the deduped, id-filtered proposal), whose
/// own `count` is passed through when there is nothing to apply.
///
/// With no overrides `text` IS `entries`, byte for byte: an import nobody
/// reviewed appends exactly what it always did. With them, every
/// untouched transaction is still hledger's own bytes and the edited ones are
/// the engine's surgical rewrites — see [`StagedText`].
///
/// # Errors
/// `409` naming a staged transaction whose fingerprint is stale; `400` for a
/// refused op; `500` when overrides were sent for a proposal our parser cannot
/// read.
fn reviewed(
    state: &AppState,
    entries: &str,
    count: usize,
    overrides: &[WireOverride],
) -> Result<Reviewed, AppError> {
    import_review::check_override_count(overrides.len())?;
    let mut staged = match StagedText::parse(entries) {
        Ok(staged) => staged,
        Err(error) if overrides.is_empty() => {
            return Ok(Reviewed {
                staged: None,
                text: entries.to_string(),
                count,
                unavailable: Some(error.to_string()),
            });
        }
        Err(error) => return Err(error),
    };
    if overrides.is_empty() {
        return Ok(Reviewed {
            staged: Some(staged),
            text: entries.to_string(),
            count,
            unavailable: None,
        });
    }
    let edits = import_review::csv_edits(&staged, overrides);
    // A `replace` op's amounts take the OPEN journal's styles, as the batch
    // route's do.
    staged.apply(&edits, &state.snapshot().raw)?;
    Ok(Reviewed {
        count: staged.len(),
        text: staged.text(),
        staged: Some(staged),
        unavailable: None,
    })
}

/// The raw CSV record behind each staged transaction — one more
/// `hledger print -O json` over the same copy of the CSV the dry run read,
/// with the same rules file and aliases. See [`import_review::align_records`].
fn records_for(plan: &Plan, csv: &Path, staged: Option<&StagedText>) -> WireRecords {
    let fields = plan
        .rules_doc
        .settings()
        .fields
        .map(|setting| setting.value);
    let canonical = std::fs::read_to_string(plan.staged.data()).unwrap_or_default();
    let printed =
        staged.and_then(|_| print_json(&plan.hledger, csv, &plan.rules, &plan.aliases.merged));
    import_review::align_records(
        printed.as_ref(),
        &canonical,
        plan.skip,
        staged.map(StagedText::generated),
        fields,
        clip_row,
    )
}

/// What the "equivalent command" panel adds under [`cli_invocation`]'s line
/// when the import carries review edits: the command line does
/// not repeat them, so it is no longer exactly this import. Takes
/// [`CliRun::reviewed_edits`].
fn cli_note(reviewed_edits: usize) -> Option<String> {
    let plural = if reviewed_edits == 1 { "" } else { "s" };
    (reviewed_edits > 0).then(|| format!("plus {reviewed_edits} reviewed edit{plural}"))
}

/// The same import proposed **without** hledger's date-based dedup: the run in a
/// directory with no `.latest` beside the CSV.
///
/// Two callers want it and it is one subprocess, so it is run once and shared.
/// [`skipped_by_dedup`] wants the *count* — the difference between the two
/// proposals is exactly what dedup removed, measured rather than inferred, which
/// is the only way to be sure because hledger reports a dropped row nowhere at
/// all. [`reconcile_ids`] wants the *entries*, and for a sharper reason: the rows
/// `.latest` hides are precisely the ones an id match has something to say about.
/// A hold that settled two weeks ago is behind the marker, so the ordinary
/// proposal does not contain it and no amount of matching against that proposal
/// could ever notice. That is the pending/settled bug, restated as a data-flow fact.
///
/// `None` when the destination carries no dedup state: there is then nothing
/// `.latest` could be hiding, and the ordinary proposal already *is* this one.
/// Also `None` when hledger refused the second run, which is the same
/// "say nothing rather than guess" answer this function has always given.
fn bare_proposal(plan: &Plan) -> Result<Option<BareProposal>, AppError> {
    let (vault, dir) = plan.latest_dir();
    let Some(marker) = stage::latest_marker(vault, &dir, &plan.csv_name) else {
        return Ok(None);
    };
    let bare = plan
        .staged
        .run(RUN_BARE, &plan.csv_name, None, plan.skip)
        .map_err(stage_failed)?;
    let output = run(
        import_invocation(
            &plan.hledger,
            &plan.target,
            &plan.rules,
            &bare,
            &plan.aliases.merged,
            ImportRun::Preview,
        ),
        "measure what import de-duplication would skip",
    )?;
    if !output.success() {
        return Ok(None);
    }
    Ok(Some(BareProposal {
        marker,
        entries: output.stdout_lossy(),
        status: output.stderr_lossy(),
    }))
}

/// What every row of this statement would import into, ignoring `.latest`.
struct BareProposal {
    /// The newest date `.latest` records — what rows are being hidden *from*.
    marker: String,
    /// hledger's stdout: every row the rules file proposes, deduped by nothing.
    entries: String,
    /// hledger's stderr, for the count fallback [`reported_count`] reads.
    status: String,
}

/// What matching this statement's rows against the journal by id turned up, and
/// the proposal with the rows the journal already holds taken out of it.
struct IdReconciliation {
    /// `entries`, minus every row whose id the journal already carries. When
    /// nothing was removed this is `entries` byte for byte — see
    /// [`reimport::retain_new`].
    entries: String,
    /// How many transactions that leaves: the `count` a preview reports and the
    /// `imported` a commit reports.
    count: usize,
    /// Rows whose only difference is the clearing status, in proposal order.
    flips: Vec<StatusFlip>,
    /// Rows no transaction in the journal claims.
    new: usize,
    /// Rows the journal already holds, identically.
    unchanged: usize,
    /// Rows the journal holds differently, in proposal order: the row's id and
    /// every disagreement, both **raw**. Kept whole and untreated —
    /// [`IdReconciliation::wire`] is the one place that redacts and clips for a
    /// response body, so the count beside the list is always the true one and
    /// there is a single place to check the hygiene was applied.
    conflicting: Vec<(
        String,
        ledgeline_core::model::Tindex,
        Vec<reimport::FieldDiff>,
    )>,
    /// Rows `.latest` hides from the proposal that the journal already holds
    /// by id — what [`skipped_by_dedup`] must not report as missing.
    held_behind_latest: usize,
}

/// One clearing status this statement moved.
struct StatusFlip {
    /// The row id, as the rules file wrote it.
    id: String,
    /// What the journal says today.
    from: &'static str,
    /// What this statement says.
    to: &'static str,
    /// The status to write.
    new_status: Status,
    /// Whether the transaction lives in the file this import writes to, which is
    /// the only file a flip is ever applied in. See
    /// [`WireStatusChange::applied`].
    in_target: bool,
}

impl IdReconciliation {
    /// The report for one call site.
    ///
    /// `applied` is `false` for a dry-run, which previews and writes nothing; a
    /// commit passes `true` and each row is then reported as written exactly
    /// when it was in range to be.
    ///
    /// Every string that leaves here goes through [`reported`] first. These are
    /// a bank's own ids and a journal's own descriptions and amounts rather than
    /// paths this server resolved, so security layer 5 is not obviously in play
    /// — which is the argument for applying it here anyway, rather than for
    /// reasoning once that it need not be.
    fn wire(&self, redactor: &Redactor, applied: bool) -> WireIdMatches {
        WireIdMatches {
            new: self.new,
            unchanged: self.unchanged,
            status_changed: self
                .flips
                .iter()
                .take(MAX_ID_REPORTS)
                .map(|flip| WireStatusChange {
                    id: reported(redactor, &flip.id),
                    from: flip.from,
                    to: flip.to,
                    applied: applied && flip.in_target,
                })
                .collect(),
            status_changed_total: self.flips.len(),
            conflicting: self
                .conflicting
                .iter()
                .take(MAX_ID_REPORTS)
                .map(|(id, index, diffs)| WireConflict {
                    id: reported(redactor, id),
                    index: index.0,
                    diffs: diffs
                        .iter()
                        .take(MAX_ID_DIFFS)
                        .map(|diff| WireFieldDiff {
                            // Our own phrase, not the user's own text.
                            field: diff.field.clone(),
                            existing: reported(redactor, &diff.existing),
                            incoming: reported(redactor, &diff.incoming),
                        })
                        .collect(),
                })
                .collect(),
            conflicting_total: self.conflicting.len(),
        }
    }
}

/// Match this statement's rows against the journal by the id its rules file
/// writes — or answer `None`, which is "behave exactly as before".
///
/// # The opt-in, and where it actually lives
///
/// `None` comes back whenever no proposed row carries the `id` tag, which is
/// every rules file written before this feature existed. Everything downstream
/// then reads the untouched `entries`, so an import with no id in its rules file
/// is byte-for-byte the import it was — not "equivalent to", the same bytes,
/// because [`reimport::retain_new`] hands back the very `&str` it was given when
/// there is nothing to drop.
///
/// It is decided **observationally**, from hledger's own output, rather than by
/// reading the rules file for a `comment id:` line. A rules file that declares
/// one over a column that turns out to be empty then gets the same silence as
/// one that declares nothing, which is the honest answer: there are no ids here.
///
/// # Which proposal is classified, and which is filtered
///
/// They are not the same one, and that is the whole fix. Rows are **classified**
/// against [`bare_proposal`] — the dedup-free run — because the rows worth
/// talking about are exactly the ones `.latest` hides: a hold that settled last
/// week is behind the marker, so it is not in the ordinary proposal at all and
/// matching against that proposal could never see it. Rows are **filtered** out
/// of the ordinary proposal, because that is the text a commit appends.
///
/// The asymmetry is deliberate and is the safety property. Reading the id as
/// authority to *import* a row `.latest` declined would resurrect rows a journal
/// holds untagged — every transaction imported before the rules file grew its
/// `comment id:` line — and duplicate them. So an id may only ever subtract.
///
/// # When our parser cannot read the proposal
///
/// hledger can emit a proposal our parser refuses. That used to answer `None`
/// too — "no ids" — which quietly imported, again, every row the journal
/// already held by id. Now it is [`IdOutcome::Unavailable`] with the parse
/// error whenever the text visibly carries an `id:` tag ([`mentions_id_tag`]):
/// a preview says id matching is off and why, and a commit refuses.
fn reconcile_ids(
    state: &AppState,
    plan: &Plan,
    entries: &str,
    bare: Option<&BareProposal>,
) -> IdOutcome {
    let unavailable = |text: &str, error: ledgeline_core::ParseError| {
        if mentions_id_tag(text) || mentions_id_tag(entries) {
            IdOutcome::Unavailable(error.to_string())
        } else {
            IdOutcome::Off
        }
    };
    let proposed = match ledgeline_core::parse_journal(entries, "proposed") {
        Ok(proposed) => proposed,
        Err(error) => return unavailable(entries, error),
    };
    // Parsed only when it is a DIFFERENT text: with no `.latest` beside the CSV
    // the two runs produce the same proposal and there is nothing to re-read.
    let dedup_free = match bare {
        Some(bare) => match ledgeline_core::parse_journal(&bare.entries, "proposed") {
            Ok(journal) => Some(journal),
            Err(error) => return unavailable(&bare.entries, error),
        },
        None => None,
    };
    let classified = dedup_free
        .as_ref()
        .map_or(&proposed.transactions, |journal| &journal.transactions);

    let snapshot = state.snapshot();
    let index = reimport::build_index(&snapshot.journal, reimport::ID_TAG);
    let Some(rows) = reimport::reconcile(&index, classified, reimport::ID_TAG) else {
        return IdOutcome::Off;
    };

    let mut new = 0;
    let mut unchanged = 0;
    let mut flips = Vec::new();
    let mut conflicting = Vec::new();
    for row in &rows {
        match &row.classification {
            RowClassification::New => new += 1,
            RowClassification::Unchanged => unchanged += 1,
            RowClassification::StatusOnly {
                existing_status,
                new_status,
                ..
            } => flips.push(StatusFlip {
                id: row.id.clone(),
                from: reimport::status_word(*existing_status),
                to: reimport::status_word(*new_status),
                new_status: *new_status,
                // Decided here, from the journal as it stands before anything is
                // written, because the answer cannot change afterwards: the only
                // rows an import appends are `New` ones, whose ids are by
                // definition not in this list.
                in_target: index
                    .get(&row.id)
                    .is_some_and(|(txn, _)| txn.source_file == plan.target_key()),
            }),
            // Raw and whole; `IdReconciliation::wire` does the redacting and the
            // clipping, in one place, for both lists.
            RowClassification::Conflicting { index, diffs } => {
                conflicting.push((row.id.clone(), *index, diffs.clone()));
            }
        }
    }

    let kept = reimport::retain_new(entries, &proposed.transactions, &index, reimport::ID_TAG);
    // The kept text is hledger's own, minus whole transactions, so it is still a
    // journal — `reimport`'s own round-trip tests pin that — and our parser is
    // the authority on how many it holds.
    let count = count_transactions(&kept).unwrap_or(proposed.transactions.len());
    // The rows `.latest` hides that the journal already holds by id: they are
    // not "missing from this import", so the dedup warning must not count
    // them (they are already in `unchanged`, or a flip, or a conflict).
    let held = |txns: &[ledgeline_core::model::Transaction]| {
        txns.iter()
            .filter(|txn| {
                reimport::id_of(txn, reimport::ID_TAG).is_some_and(|id| index.get(id).is_some())
            })
            .count()
    };
    let held_behind_latest = dedup_free.as_ref().map_or(0, |journal| {
        held(&journal.transactions).saturating_sub(held(&proposed.transactions))
    });
    IdOutcome::Matched(IdReconciliation {
        entries: kept.into_owned(),
        count,
        flips,
        new,
        unchanged,
        conflicting,
        held_behind_latest,
    })
}

/// What [`reconcile_ids`] made of a proposal.
enum IdOutcome {
    /// No proposed row carries an id: the import is exactly what it was
    /// before id matching existed.
    Off,
    /// Rows matched by id, and the proposal net of the ones already held.
    Matched(IdReconciliation),
    /// Proposed rows carry an id, but our parser cannot read the proposal, so
    /// which of them the journal already holds is unknown. The parse error.
    Unavailable(String),
}

impl IdOutcome {
    /// The reconciliation, when there is one.
    fn matched(&self) -> Option<&IdReconciliation> {
        match self {
            Self::Matched(ids) => Some(ids),
            Self::Off | Self::Unavailable(_) => None,
        }
    }

    /// Why id matching is off for a proposal that carries ids, if it is.
    fn unavailable(&self) -> Option<&str> {
        match self {
            Self::Unavailable(reason) => Some(reason),
            Self::Off | Self::Matched(_) => None,
        }
    }

    /// A commit's refusal when id matching is unavailable: importing anyway
    /// would append, again, every row the journal already holds by id.
    fn refuse_unavailable(&self, redactor: &Redactor, journal_id: &str) -> Result<(), AppError> {
        match self.unavailable() {
            None => Ok(()),
            Some(reason) => Err(AppError::BadRequest(format!(
                "nothing was imported into {}: the rows carry an id: tag, but Ledgeline could \
                 not read hledger's proposal to check which of them the journal already holds, \
                 so importing could duplicate them. The proposal could not be read: {}",
                quoted(journal_id),
                redactor.apply(reason),
            ))),
        }
    }
}

/// Whether `text` — journal text our parser could not read — visibly carries
/// a non-empty `id:` tag in a comment. Deliberately loose: it only decides
/// between "say id matching is unavailable" and "say nothing", and a false
/// positive costs a refusal with the reason, never a duplicate.
fn mentions_id_tag(text: &str) -> bool {
    let tag = format!("{}:", reimport::ID_TAG);
    text.lines().any(|line| {
        let Some(at) = line.find(';') else {
            return false;
        };
        let comment = &line[at + 1..];
        comment.match_indices(&tag).any(|(i, _)| {
            let starts_tag = comment[..i]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || c == ',' || c == ';');
            let has_value = comment[i + tag.len()..]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace() && c != ',');
            starts_tag && has_value
        })
    })
}

/// Sync the clearing statuses an id match found, on a **commit**.
///
/// The one place the import pipeline writes an *existing* transaction, and it
/// does so through [`edit_api::set_statuses`](crate::edit_api::set_statuses) —
/// the same `lock_editor` → `bound` → `set_status` → `save_and_publish`
/// sequence, with the same re-sync on a partial failure, that
/// `PATCH /api/transactions/{index}` has always used. Nothing new writes a
/// journal.
///
/// Confined to [`Plan::target`], the one file this commit writes, so a flip
/// cannot land anywhere this request had no permission for. A status-only match in some other included file is reported with
/// `applied: false` rather than written.
///
/// Runs **after** the append and the catch-up, so it is the last write and a
/// failure here leaves an import that landed and statuses that did not — a state
/// the next run of the same import repairs by itself, which the message says.
fn apply_status_flips(
    state: &AppState,
    plan: &Plan,
    ids: Option<&IdReconciliation>,
) -> Result<(), AppError> {
    let wanted: Vec<(String, Status)> = ids
        .into_iter()
        .flat_map(|ids| ids.flips.iter())
        .filter(|flip| flip.in_target)
        .map(|flip| (flip.id.clone(), flip.new_status))
        .collect();
    if wanted.is_empty() {
        return Ok(());
    }

    // The append moved every transaction after the target file's own end, so a
    // `Tindex` taken before it may now name a neighbour. Re-read, then resolve
    // each row against THAT journal by its id — see `set_statuses`, which takes
    // a callback for exactly this reason.
    let pending = wanted.len();
    if let Some(Err(error)) = state.reopen_editor() {
        return Err(AppError::Internal(format!(
            "the import landed, but the journal could not be re-read to sync {pending} cleared \
             status(es): {}. Run the same import again to retry them — an id match means nothing \
             will be imported twice.",
            plan.redactor.apply(&error.to_string())
        )));
    }
    let target = plan.target_key();
    crate::edit_api::set_statuses(state, &move |journal| {
        let index = reimport::build_index(journal, reimport::ID_TAG);
        wanted
            .iter()
            .filter_map(|(id, status)| {
                let (txn, carriers) = index.get(id)?;
                // Re-asked of the journal actually being written: exactly one
                // transaction to name, in the file this import may write, and
                // not already saying what would be set.
                (carriers == 1 && txn.source_file == target && txn.status != *status)
                    .then_some((txn.index, *status))
            })
            .collect()
    })
    .map(|_| ())
}

/// A value from a bank's statement or a user's own journal, made safe for a
/// response body: any path this server resolved rewritten back into the handle
/// the caller already has (security layer 5), then bounded.
///
/// Verbatim otherwise, on the same terms as [`WireProposal::entries`] and
/// [`WireRename`]: this is the user's own text coming back to them, and
/// paraphrasing it would defeat the point of showing a diff at all.
fn reported(redactor: &Redactor, value: &str) -> String {
    clipped(&redactor.apply(value))
}

/// [`reported`]'s length bound, on its own so it can be tested as itself.
fn clipped(value: &str) -> String {
    let mut clipped: String = value.chars().take(MAX_FIELD_CHARS).collect();
    if clipped.len() < value.len() {
        clipped.push('…');
    }
    clipped
}

/// How many rows `.latest` dedup would silently drop, and from when.
///
/// Pure, over the two proposals [`bare_proposal`] already measured. `None` when
/// the destination has no dedup state, in which case there is nothing that could
/// have been dropped.
///
/// `proposed` is the ordinary proposal's count BEFORE the id match took
/// anything out: measuring against the id-filtered count would report every
/// row the journal already holds as "skipped" too. `held` is how many of the
/// hidden rows the journal already holds by id
/// ([`IdReconciliation::held_behind_latest`]) — reported as `unchanged` by the
/// id match, so not again here, and not missing from the journal at all.
fn skipped_by_dedup(
    proposed: usize,
    held: usize,
    bare: Option<&BareProposal>,
) -> Option<WireSkipped> {
    let bare = bare?;
    let without = count_transactions(&bare.entries)
        .or_else(|| reported_count(&bare.status, "would import"))
        .unwrap_or(proposed);
    without
        .checked_sub(proposed)
        .map(|dropped| dropped.saturating_sub(held))
        .filter(|dropped| *dropped > 0)
        .map(|dropped| WireSkipped {
            older_than: bare.marker.clone(),
            count: dropped,
        })
}

/// Which accounts the forwarded aliases rewrote, measured against a second
/// dry-run with none.
///
/// A silent account rewrite immediately before an irreversible write is exactly
/// the thing that has to be on the screen, so this answers with hledger's own
/// before-and-after rather than with our idea of what its regexes do.
///
/// The two runs see the same file, the same rules and the same `.latest`, so
/// their proposals are the same transactions in the same order and the postings
/// line up index for index. A shape mismatch (which would mean the aliases
/// changed how many entries there are — they cannot) answers with no renames
/// rather than with a guess.
///
/// `None` when no alias is in force: there is nothing to say, and no subprocess
/// is spawned to say it.
///
/// # It also answers the command-line-parity question, and shares a run to do it
///
/// Two baselines are wanted, and the second is nearly free:
///
/// * **no aliases at all** → what the rules file alone produces, which is what
///   `renames` is measured against;
/// * **exactly the aliases a config file supplies** → what a terminal
///   `hledger import` would produce, which is what [`WireCliParity`] is measured
///   against.
///
/// With no config file the two baselines are the same command line, so the second
/// costs nothing. With one they differ and it costs a third `--dry-run`, and only
/// then. When the merged set is *equal* to the config's, the two command lines
/// are identical and parity holds by construction with no run at all.
fn alias_effect(
    plan: &Plan,
    staged: &Path,
    entries: &str,
) -> Result<Option<WireAliasEffect>, AppError> {
    if plan.aliases.merged.is_empty() {
        return Ok(None);
    }
    let propose = |aliases: &[String], what: &str| -> Result<Option<String>, AppError> {
        let output = run(
            import_invocation(
                &plan.hledger,
                &plan.target,
                &plan.rules,
                staged,
                aliases,
                ImportRun::Preview,
            ),
            what,
        )?;
        Ok(output.success().then(|| output.stdout_lossy()))
    };

    let bare = propose(&[], "measure what the journal's aliases rewrite")?;
    let renames = bare
        .as_deref()
        .map(|bare| renames_between(bare, entries))
        .unwrap_or_default();

    // What a plain command-line `hledger import` would propose.
    let cli = if plan.aliases.identical_to_conf() {
        None
    } else if plan.aliases.conf.is_empty() {
        bare
    } else {
        propose(
            &plan.aliases.conf,
            "measure what a command-line import would produce",
        )?
    };
    let differences = cli
        .as_deref()
        .map(|cli| renames_between(cli, entries))
        .unwrap_or_default();

    let rename = |(from, to): (String, String)| WireRename {
        from: plan.redactor.apply(&from),
        to: plan.redactor.apply(&to),
    };
    Ok(Some(WireAliasEffect {
        forwarded: plan.aliases.merged.len(),
        renames: renames.into_iter().map(rename).collect(),
        cli: cli_parity(plan, differences.into_iter().map(rename).collect()),
    }))
}

/// The divergence notice, and the fix it offers.
///
/// `differences` is the measurement and is the only thing that decides whether
/// there is anything to say. Nothing here compares alias strings to reach that
/// verdict — a user who wrote an equivalent mapping into their config in a
/// spelling of their own gets silence, which is the correct response to a config
/// that already works.
///
/// The additions are computed only when there IS a divergence, and each is
/// [`hledger_conf::conf_argument`]'s output for one of the journal's aliases: the
/// same bytes the write route will produce, so what the screen shows is what the
/// file gets. An alias that cannot be expressed in a config file at all is listed
/// with its reason rather than dropped.
fn cli_parity(plan: &Plan, differences: Vec<WireRename>) -> WireCliParity {
    let matches = differences.is_empty();
    let target = resolve_conf(&plan.location);
    let outside = plan.conf.as_ref().is_some_and(|conf| conf.outside);
    let (additions, refusals) = if matches {
        (Vec::new(), Vec::new())
    } else {
        target.missing(&plan.declared)
    };
    WireCliParity {
        matches,
        differences,
        conf_path: plan.conf.as_ref().map(|conf| conf.id.clone()),
        conf_outside: outside,
        conf_hijacked_by: plan.conf.as_ref().and_then(|conf| conf.hijacked_by.clone()),
        conf_unforwarded: plan.conf.as_ref().map_or(0, |conf| conf.unforwarded),
        additions,
        refusals,
        revision: target.revision,
        // A config in force ABOVE the journal's directory is reported, never
        // written — but creating one beside the journal is still allowed, and it
        // is what fixes the import, because hledger uses the NEAREST file. The
        // UI says that shadowing will happen; it is not something to do silently.
        writable: target.writable,
    }
}

/// The `--alias` lines a config file is missing, and the aliases that cannot
/// become one.
///
/// "Missing" is compared in the **config file's** form, not the command line's:
/// a plain `PW Roth IRA - 3077=X` is written as `/^PW.Roth.IRA.-.3077($|:)/=X\1`,
/// so comparing the two spellings would offer to add a line that is already
/// there. Compared this way the operation is idempotent — press the button twice
/// and the second press adds nothing — which is the property that matters.
fn conf_additions(
    declared: &[aliases::Forwarded],
    present: &[String],
) -> (Vec<String>, Vec<WireConfRefusal>) {
    let mut additions: Vec<String> = Vec::new();
    let mut refusals: Vec<WireConfRefusal> = Vec::new();
    for alias in declared {
        // Only aliases that reach an import at all. One refused by
        // `ledgeline_core::aliases` (an `end aliases` closed it, it is empty)
        // already has its own reason on the Account Aliases screen; repeating it
        // here as a config problem would name the wrong cause.
        if alias.argument().is_none() {
            continue;
        }
        match hledger_conf::conf_argument(&alias.pattern, &alias.replacement, alias.regex) {
            Ok(argument) if present.contains(&argument) || additions.contains(&argument) => {}
            Ok(argument) => additions.push(argument),
            Err(refusal) => refusals.push(WireConfRefusal {
                pattern: alias.pattern.clone(),
                replacement: alias.replacement.clone(),
                reason: refusal.code(),
                message: refusal.message(),
            }),
        }
    }
    (additions, refusals)
}

/// The distinct `(before, after)` account pairs between two proposals of the
/// same import, in first-seen order.
///
/// Our own parser reads both, so this never scrapes hledger's layout — the same
/// decision [`count_transactions`] makes. A text that will not parse yields
/// nothing, because a rename list derived from half a parse is worse than none.
fn renames_between(before: &str, after: &str) -> Vec<(String, String)> {
    /// Enough to see what is happening, few enough to render. A statement with
    /// more distinct accounts than this has a rules file problem, not an alias
    /// one.
    const MAX_RENAMES: usize = 50;
    let read = |text: &str| ledgeline_core::parse_journal(text, "proposed").ok();
    let (Some(before), Some(after)) = (read(before), read(after)) else {
        return Vec::new();
    };
    let mut seen: Vec<(String, String)> = Vec::new();
    for (plain, aliased) in before.transactions.iter().zip(after.transactions.iter()) {
        for (plain, aliased) in plain.postings.iter().zip(aliased.postings.iter()) {
            let pair = (plain.account.0.clone(), aliased.account.0.clone());
            if pair.0 != pair.1 && !seen.contains(&pair) && seen.len() < MAX_RENAMES {
                seen.push(pair);
            }
        }
    }
    seen
}

/// Refuse an import whose destination carries dedup state this process cannot
/// read.
///
/// **"No `.latest` at all" is not this case**, and telling the two apart is the
/// whole point. A first import of a file of this name has no dedup state,
/// nothing could be skipped, and it proceeds in silence — that is
/// [`stage::Latest::Absent`]. What is refused is a `.latest.NAME` that *exists*
/// and cannot be carried into the run directory, because the alternative is the
/// worst shape a bug in this module takes:
///
/// * the dry-run runs with no dedup state, so every row looks new;
/// * [`skipped_by_dedup`] has no marker either, so the "N rows would be skipped"
///   warning also says nothing;
/// * the commit reads the **real** directory, where the state file still is, and
///   imports what dedup leaves — far fewer rows than the screen promised.
///
/// hledger exits 0 at every step, so nothing else in the pipeline notices. The
/// preview stops being the bytes and there is no error to read.
///
/// A `409` rather than a `500`: nothing here is broken, there is a file on the
/// user's disk in a state this import will not proceed against, and the sentence
/// names it.
fn refuse_unusable_dedup_state(
    location: &JournalLocation,
    destination: &VaultPath,
    csv_name: &str,
    handle: &str,
) -> Result<(), AppError> {
    let dir = destination.parent().unwrap_or_default();
    match stage::latest_state(&**location.vault(), &dir, csv_name) {
        stage::Latest::Absent | stage::Latest::Present(_) => Ok(()),
        stage::Latest::Unusable(reason) => Err(AppError::Conflict(format!(
            "{} records which rows of {} hledger has already imported, and it {reason}. Going \
             ahead without it would treat every row as new, so nothing was done. Inspect that \
             file, or move it aside to start this statement's de-duplication over.",
            quoted(&stage::latest_name(csv_name)),
            quoted(handle),
        ))),
    }
}

/// A `500` for a staging-area I/O failure, with the error's own sentence.
///
/// `std::fs` errors render as a fixed phrase plus the OS code (`Permission
/// denied (os error 13)`) and never carry the path they were about, and the
/// staging area's own errors are sentences it wrote for the user (a dedup state
/// file it cannot read, and why). Both are what a person needs to act on; the
/// bare [`std::io::ErrorKind`] alone (`other error`, `invalid data`) is not.
fn stage_failed(error: std::io::Error) -> AppError {
    AppError::Internal(format!(
        "this upload could not be prepared for import: {error}"
    ))
}

/// `POST /api/import/commit` — write the CSV, run the import, report.
pub(crate) async fn commit(
    State(state): State<AppState>,
    payload: Result<Json<WireCommitRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(crate::error::editing_disabled());
    }
    // Serialize imports against each other. Two concurrent commits into one
    // journal would interleave hledger's appends and each other's `.latest`
    // writes; held across the `.await` below, which is why it is a tokio mutex.
    // The guard is taken from a CLONE so `state` itself can move into the
    // blocking closure: `AppState::clone` shares every `Arc` inside it, so the
    // mutex the clone locks is the one the closure's state would have locked.
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || run_commit(&state, &request)).await?;
    Ok(no_store(body))
}

/// The whole of `commit`, synchronously. Every `?` above the CSV write is a
/// decision not to write anything at all.
///
/// # Ledgeline appends; hledger only ever proposes and remembers
///
/// The obvious shape — hand the CSV to `hledger import` and let it append — is
/// not what happens. The write is three steps instead of one:
///
/// 1. `import --dry-run` → the deduped proposal, on stdout, which is **exactly
///    what the dry-run route returned** to the screen;
/// 2. append it with [`Vault::replace`], pinned to the journal as this commit
///    read it, byte-compatibly with hledger's own append ([`appended_text`]);
/// 3. `import --catchup` → hledger records `.latest.NAME` itself, so the dedup
///    state stays the thing hledger maintains rather than something Ledgeline
///    now has an opinion about.
///
/// What that buys: **the preview is the bytes**. There is no second rendering
/// that could drift from the one the user approved — and, deliberately, no
/// re-styling step either. Imported amounts keep hledger's own spelling, even
/// when the tree declares a `commodity` style they do not match; `docs/development/imports-internals.md`
/// § "Commodity style" records why re-printing them is a hazard rather than a
/// polish.
///
/// # What happens if the catch-up fails
///
/// It is the one genuinely new failure this shape introduces. The entries would
/// be in the journal while `.latest` still pointed at the previous import — and
/// the next import of the same statement would propose them **again** and
/// silently duplicate them.
///
/// So a failed catch-up **rolls the journal back** to the bytes read a moment
/// earlier under the write mutex, and reports. The commit becomes all-or-nothing
/// for that failure, which is the property [`preflight_assertion`] already
/// established for a mistyped balance. If the roll-back itself fails, the error
/// says so in as many words and names the duplication risk, because that is a
/// state a person has to be told about rather than one to paper over.
fn run_commit(state: &AppState, request: &WireCommitRequest) -> Result<WireCommit, AppError> {
    let plan = Plan::resolve(state, &request.plan)?;
    // The review edits to EXISTING journal transactions, checked
    // as the batch route checks them — and every index must name a transaction
    // the journal holds — before anything is written.
    crate::review_api::check_edits(&request.journal_edits)?;
    import_review::check_override_count(request.plan.overrides.len())?;
    check_journal_edit_indices(state, &request.journal_edits)?;

    // Sequencing rule 4: a statement balance that would not hold refuses the
    // WHOLE commit, before the CSV is written and before the import runs. See
    // `preflight_assertion`.
    if request.write_assertion {
        preflight_assertion(&plan, &request.plan)?;
    }

    // Stale review edits refuse the WHOLE commit before anything is
    // written, the CSV included. The overrides are checked against the same
    // proposal the dry run regenerates (one more preview, only when there are
    // overrides); the journal edits' fingerprints against the editor. Both are
    // checked again at the point of writing, under the locks that make it
    // stick — this is so a stale edit costs nothing, not what makes it safe.
    if !request.plan.overrides.is_empty() {
        preflight_overrides(state, &plan, &request.plan)?;
    }
    if !request.journal_edits.is_empty() {
        preflight_journal_edits(state, &request.journal_edits)?;
    }

    // Sequencing rule 2: the CSV goes to its FINAL destination first, so the
    // import writes `.latest` next to the file it will consult next time.
    //
    // ALIGNED, and this is the one place where that is not merely a copy's
    // property. The two invocations below read `plan.destination` — they have
    // to, or hledger would key `.latest` to a name in a temp directory — so an
    // unpadded file here is a commit that imports the wrong rows — or none at
    // all — under a genuine `skip 3`, exits 0, and reports the number it got as
    // though it were the number there was. It is also the file the user keeps
    // and re-imports, from this screen or from a terminal, with that same rules
    // file: padding it is what makes those two agree.
    // `convert::align_to_skip` argues the frame mismatch in full.
    let csv = std::fs::read_to_string(plan.staged.data()).map_err(stage_failed)?;
    let csv = convert::align_to_skip(&csv, plan.skip);
    let vault = plan.location.vault();
    vault
        .write_atomic(&plan.destination_path, csv.as_bytes())
        .map_err(|error| {
            AppError::Internal(format!(
                "{} could not be written: {}. Nothing else was changed.",
                quoted(&request.plan.csv_path),
                error.kind()
            ))
        })?;

    // The journal as this commit found it, PINNED: its identity and bytes. Every
    // journal write below insists on finding the file exactly as this commit
    // last left it, so a symlink swapped in during the hledger runs is refused
    // rather than followed, and an edit the user saved in that window is
    // reported as a conflict rather than overwritten with `before + appended`.
    let (before, pin) = vault
        .read_pinned(&plan.target_path, None)
        .map_err(|error| journal_unreadable(error.into()))?;
    let output = run(
        import_invocation(
            &plan.hledger,
            &plan.target,
            &plan.rules,
            &plan.destination,
            &plan.aliases.merged,
            ImportRun::Preview,
        ),
        "run the import",
    )?;
    if !output.success() {
        return Err(AppError::BadRequest(format!(
            "the import failed and nothing was added to {}. hledger said:\n{}",
            quoted(&request.plan.journal_id),
            crate::error::tool_output_tail(&plan.redactor.apply(&output.stderr_lossy()))
        )));
    }
    // The same one step the dry-run route ran, from the same `Plan` — which is
    // what makes the preview the bytes.
    let proposal = output.stdout_lossy();

    // …and the same id reconciliation the dry-run ran, for the same reason: the
    // two must not be able to disagree about which rows are new. It is run here
    // rather than trusted from the preview's response because the UI is not a
    // security boundary.
    let bare = bare_proposal(&plan)?;
    let outcome = reconcile_ids(state, &plan, &proposal, bare.as_ref());
    outcome.refuse_unavailable(&plan.redactor, &request.plan.journal_id)?;
    let ids = outcome.matched();
    let (entries, imported) = match ids {
        Some(ids) => (ids.entries.as_str(), ids.count),
        None => (
            proposal.as_str(),
            count_transactions(&proposal)
                .or_else(|| reported_count(&output.stderr_lossy(), "would import"))
                .unwrap_or(0),
        ),
    };

    // The review overrides, on the regenerated proposal: the same
    // function the dry run applied them with, so these are the bytes it showed.
    let reviewed = reviewed(state, entries, imported, &request.plan.overrides)?;
    let imported = reviewed.count;
    let appended = appended_text(&reviewed.text);

    // The review edits to existing transactions, saved FIRST and under
    // the editor lock, which is then held until the append and the catch-up
    // have landed: one lock, and either all of it lands or none of it does.
    // `undo` holds each edited file's bytes from before, for the roll-back.
    let journal_edited = request.journal_edits.len();
    let mut held = if request.journal_edits.is_empty() {
        None
    } else {
        Some(save_journal_edits(state, &request.journal_edits)?)
    };
    // The edits may have rewritten the target itself; the append must build on
    // what is there now. (The editor's save refused a target changed since it
    // was read, so this is the bytes the edits produced.)
    let (before, pin) = match &held {
        Some(edits) if edits.touched(&plan.target_path) => {
            match vault.read_pinned(&plan.target_path, None) {
                Ok(read) => read,
                Err(error) => {
                    return Err(undone(state, &mut held, journal_unreadable(error.into())));
                }
            }
        }
        _ => (before, pin),
    };

    let pin = if appended.is_empty() {
        pin
    } else {
        let appended = in_journal_terminator(&before, &appended);
        let combined = [before.as_slice(), appended.as_bytes()].concat();
        let appended =
            vault
                .replace(&plan.target_path, &combined, &pin)
                .map_err(|error| match error {
                    VaultError::Changed { .. } => AppError::Conflict(format!(
                        "{} changed on disk while the import was being prepared, so nothing was \
                     added to it. The CSV was saved; reload and import again.",
                        quoted(&request.plan.journal_id),
                    )),
                    other => AppError::Internal(format!(
                        "{} could not be written: {}. The CSV was saved and the journal is \
                     unchanged.",
                        quoted(&request.plan.journal_id),
                        other.kind()
                    )),
                });
        match appended {
            Ok(pin) => pin,
            Err(error) => return Err(undone(state, &mut held, error)),
        }
    };

    // hledger's own dedup state, recorded by hledger. Verified byte-identical to
    // what a writing import leaves behind, repeated same-date lines included.
    let complaint = match run(
        import_invocation(
            &plan.hledger,
            &plan.target,
            &plan.rules,
            &plan.destination,
            &plan.aliases.merged,
            ImportRun::Catchup,
        ),
        "record which rows have been imported",
    ) {
        Ok(output) if output.success() => None,
        Ok(output) => Some(crate::error::tool_output_tail(
            &plan.redactor.apply(&output.stderr_lossy()),
        )),
        Err(error) => Some(error.to_string()),
    };
    if let Some(complaint) = complaint {
        let error = catchup_failed(&plan, &request.plan, &before, &pin, &complaint);
        return Err(undone(state, &mut held, error));
    }
    // Landed. The editor still holds the journal as the edits left it, so it is
    // re-read now, under its own lock, before anyone else can edit against the
    // pre-append text; a failure is the file watcher's to retry.
    if let Some(edits) = held.take()
        && let Err(error) = edits.release(state)
    {
        eprintln!("ledgeline: the journal could not be re-read after an import: {error}");
    }

    if request.write_assertion {
        write_assertion(&plan, &request.plan, &pin)?;
    }

    // The status sync, and it is deliberately the LAST write: the rows it
    // touches are ones this import did not import, so nothing above depends on
    // it, and a failure here leaves an import that landed rather than a journal
    // half-written. The ordering check below then sees the flipped bytes,
    // because it reads the file. See `apply_status_flips`.
    apply_status_flips(state, &plan, ids)?;

    // With `autoSortJournal` on, put the target back in date order now, so a
    // back-dated row lands where it belongs instead of at the end. The import
    // has landed either way: a sort that refuses is logged, and the check
    // below then offers the manual re-sort, which says why.
    let sorted = if crate::ui_prefs::auto_sort_journal(state) {
        sort_in_place(&**vault, &plan.target_path, &request.plan.journal_id).unwrap_or_else(
            |error| {
                eprintln!("ledgeline: the journal could not be re-sorted after an import: {error}");
                0
            },
        )
    } else {
        0
    };

    // The ordering check reads the TARGET, and correctly so: date order is a
    // per-file property (`hledger check ordereddates` is per-file too, and a
    // sort that moved a transaction between files would be a different feature
    // entirely). It also cannot fail for an assertion reason, because it never
    // runs hledger — `sort::plan` is our own pure pass over the file's text, so
    // there is no third journal-reading invocation hiding here.
    let text = read_text(&**vault, &plan.target_path).map_err(journal_unreadable)?;
    let ordering = match sort::plan(&text) {
        Ok(plan) => WireOrdering {
            in_order: plan.unchanged,
            moves: plan.moves.iter().map(WireMove::from).collect(),
            sorted,
        },
        // A journal this module will not sort (a yearless date) is still a
        // journal we just imported into. Report it as in order rather than
        // failing a commit that has already landed.
        Err(_) => WireOrdering {
            in_order: true,
            moves: Vec::new(),
            sorted,
        },
    };

    // The journal changed underneath the editor, so re-open it: otherwise the
    // next transaction edit sees a stale fingerprint and reports a conflict the
    // user did not cause. A failure here is reported to the log rather than to
    // the client — the import itself landed, and the file watcher will retry.
    if let Some(Err(error)) = state.reopen_editor() {
        eprintln!("ledgeline: the journal could not be re-read after an import: {error}");
    }

    Ok(WireCommit {
        csv_written: request.plan.csv_path.clone(),
        journal_written: request.plan.journal_id.clone(),
        imported,
        ordering,
        // `applied: true` for every flip that was in range — `apply_status_flips`
        // above returned `Ok`, so those landed, and the ones out of range are
        // reported unwritten.
        id_matches: ids.map(|ids| ids.wire(&plan.redactor, true)),
        overrides: request.plan.overrides.len(),
        journal_edited,
    })
}

/// Every index in `edits` (an import's `journalEdits`) names a transaction
/// the journal holds, or a `404` — checked before anything is written.
fn check_journal_edit_indices(state: &AppState, edits: &[BatchEditIn]) -> Result<(), AppError> {
    let snapshot = state.snapshot();
    let transactions = &snapshot.raw.transactions;
    edits.iter().map(BatchEditIn::index).try_for_each(|index| {
        transactions
            .iter()
            .any(|txn| txn.index == index)
            .then_some(())
            .ok_or_else(|| AppError::NotFound(format!("no transaction with index {}", index.0)))
    })
}

/// The commit's override check, before anything is written: the proposal the
/// dry run would regenerate right now, with the overrides applied (and
/// discarded). See [`run_commit`].
fn preflight_overrides(
    state: &AppState,
    plan: &Plan,
    request: &WireDryRunRequest,
) -> Result<(), AppError> {
    let (latest_vault, latest_dir) = plan.latest_dir();
    let staged = plan
        .staged
        .run(
            RUN_WITH_LATEST,
            &plan.csv_name,
            Some((latest_vault, &latest_dir)),
            plan.skip,
        )
        .map_err(stage_failed)?;
    let output = run(
        import_invocation(
            &plan.hledger,
            &plan.target,
            &plan.rules,
            &staged,
            &plan.aliases.merged,
            ImportRun::Preview,
        ),
        "preview the import",
    )?;
    // A refusal here is the real import's refusal too, and it says so better.
    if !output.success() {
        return Ok(());
    }
    let proposal = output.stdout_lossy();
    let bare = bare_proposal(plan)?;
    let outcome = reconcile_ids(state, plan, &proposal, bare.as_ref());
    let entries = outcome
        .matched()
        .map_or(proposal.as_str(), |ids| ids.entries.as_str());
    reviewed(state, entries, 0, &request.overrides).map(|_| ())
}

/// The commit's journal-edit check, before anything is written: every
/// fingerprint still current, every index there. Cheap — no op is built.
fn preflight_journal_edits(state: &AppState, edits: &[BatchEditIn]) -> Result<(), AppError> {
    let guard = crate::edit_api::lock_editor(state)?;
    let editor = guard.as_ref().ok_or_else(crate::error::editing_disabled)?;
    let indices: Vec<_> = edits.iter().map(BatchEditIn::index).collect();
    for (edit, current) in edits.iter().zip(editor.transaction_fingerprints(&indices)) {
        crate::review_api::check_fingerprint(edit, current.as_ref())?;
    }
    Ok(())
}

/// The review edits a commit saved, and what it takes to take them back: the
/// editor lock (held, so nobody edits between the save and the append), and
/// each edited file's bytes from before.
struct HeldEdits<'a> {
    guard: std::sync::MutexGuard<'a, Option<ledgeline_core::JournalEditor>>,
    undo: Vec<(VaultPath, Vec<u8>)>,
    vault: Arc<dyn Vault>,
}

impl HeldEdits<'_> {
    /// Whether the edits rewrote `path`.
    fn touched(&self, path: &VaultPath) -> bool {
        self.undo.iter().any(|(edited, _)| edited == path)
    }

    /// The import landed: re-read the editor from disk (it has not seen the
    /// append) and let go of it.
    fn release(mut self, state: &AppState) -> Result<(), AppError> {
        crate::edit_api::resync_from_disk(state, &mut self.guard)
    }

    /// Something after the save failed: put every edited file back, pinned to
    /// what the save wrote (so an edit made since is never overwritten), and
    /// re-read the editor. Returns what could not be put back.
    fn undo(mut self, state: &AppState) -> Vec<String> {
        let failed: Vec<String> = self
            .undo
            .iter()
            .filter_map(|(path, bytes)| {
                let restored = self
                    .vault
                    .read_pinned(path, None)
                    .and_then(|(_, revision)| {
                        self.vault.replace(path, bytes, &revision).map(|_| ())
                    });
                restored
                    .err()
                    .map(|error| format!("{} ({})", path, error.kind()))
            })
            .collect();
        let _ = crate::edit_api::resync_from_disk(state, &mut self.guard);
        failed
    }
}

/// Apply and save an import's `journalEdits` — the batch
/// route's edits — keeping the editor locked for the rest of the commit.
fn save_journal_edits<'a>(
    state: &'a AppState,
    edits: &[BatchEditIn],
) -> Result<HeldEdits<'a>, AppError> {
    let mut guard = crate::edit_api::lock_editor(state)?;
    let editor = crate::edit_api::bound(&mut guard)?;
    // In memory, all or nothing: on any error the editor is unchanged.
    crate::review_api::apply_edits(editor, edits)?;
    let vault = Arc::clone(editor.vault());
    let undo = editor
        .dirty_sources()
        .into_iter()
        .map(|path| {
            let (bytes, _) = vault.read_pinned(&path, None).map_err(|error| {
                AppError::Internal(format!(
                    "a file the review edits change could not be read: {}; nothing was written",
                    error.kind()
                ))
            })?;
            Ok((path, bytes))
        })
        .collect::<Result<Vec<_>, AppError>>();
    let undo = match undo {
        Ok(undo) => undo,
        Err(error) => {
            crate::edit_api::resync_from_disk(state, &mut guard)?;
            return Err(error);
        }
    };
    // Re-syncs from disk itself on a failed save, which writes nothing.
    crate::edit_api::save_and_publish(state, &mut guard)?;
    Ok(HeldEdits { guard, undo, vault })
}

/// `error`, after putting back any review edits `held` saved — saying so when
/// they could not all be put back.
fn undone(state: &AppState, held: &mut Option<HeldEdits<'_>>, error: AppError) -> AppError {
    let Some(edits) = held.take() else {
        return error;
    };
    let failed = edits.undo(state);
    if failed.is_empty() {
        let message = format!("{error} The review edits to existing transactions were undone too.");
        error.with_message(message)
    } else {
        let message = format!(
            "{error} The review edits to existing transactions could NOT all be undone: {} still \
             carries them.",
            failed.join(", ")
        );
        error.with_message(message)
    }
}

/// `POST /api/import/save-csv` — keep the converted CSV, import nothing.
///
/// The other half of "or say plainly that none fit": when no rules file matches
/// a statement, converting it was still worth something and the user gets to
/// keep the result. Nothing here touches a journal, so there is no rules file,
/// no dry-run and no reconciliation — see [`WireSaveCsvRequest`] for why that is
/// a route rather than a mode.
///
/// It takes the same write mutex `commit` does: the two can name the same
/// destination, and the one guarantee a user has about this screen is that
/// exactly the files it names are the files it wrote.
pub(crate) async fn save_csv(
    State(state): State<AppState>,
    payload: Result<Json<WireSaveCsvRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(crate::error::editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || run_save_csv(&state, &request)).await?;
    Ok(no_store(body))
}

/// The whole of `save-csv`, synchronously.
///
/// Layers 1-3 are the same as a commit's, minus the two handles this path does
/// not have: the `csvPath` is validated on shape, resolved through
/// [`resolve_destination`] and confined to the include root, and the only bytes
/// written are [`convert::to_csv`]'s own output over a staged upload.
fn run_save_csv(state: &AppState, request: &WireSaveCsvRequest) -> Result<WireSavedCsv, AppError> {
    let staged = resolve_stage(state, &request.stage_id)?;
    let location = books(state, "CSV destination", &request.csv_path)?;
    let destination_path = resolve_destination(&location, &request.csv_path)?;
    let csv = std::fs::read_to_string(staged.data()).map_err(stage_failed)?;
    location
        .vault()
        .write_atomic(&destination_path, csv.as_bytes())
        .map_err(|error| {
            AppError::Internal(format!(
                "{} could not be written: {}. Nothing else was changed.",
                quoted(&request.csv_path),
                error.kind()
            ))
        })?;

    Ok(WireSavedCsv {
        csv_written: request.csv_path.clone(),
    })
}

/// The error a failed `hledger import --catchup` produces — **after putting the
/// journal back**.
///
/// This is the one failure the append-it-ourselves shape introduces, and it is
/// the dangerous kind: the entries would be in the file while hledger's dedup
/// marker still pointed at the previous import, so the very next import of that
/// statement would propose the same rows again and nobody would question three
/// extra transactions dated last month.
///
/// So the journal is restored to `before` — the bytes read moments earlier,
/// under the write mutex that `commit` and `save-csv` share — and the commit
/// reports as a whole. The mutex binds only Ledgeline, so the restore is pinned
/// to `current`, the file exactly as the append left it: a link swapped in or an
/// edit saved since is refused rather than overwritten. The CSV
/// stays where it was written, which is the same thing a failed import has
/// always left behind.
///
/// A roll-back that itself fails says so in as many words. Reporting loudly is
/// the only honest option there; carrying on and returning `200` would leave a
/// duplication waiting to happen with nothing on screen about it.
fn catchup_failed(
    plan: &Plan,
    request: &WireDryRunRequest,
    before: &[u8],
    current: &Revision,
    complaint: &str,
) -> AppError {
    match plan
        .location
        .vault()
        .replace(&plan.target_path, before, current)
    {
        Ok(_) => AppError::Internal(format!(
            "the import was undone because hledger could not record which rows it had already \
             taken. {} is exactly as it was; {} was saved. hledger said:\n{complaint}",
            quoted(&request.journal_id),
            quoted(&request.csv_path),
        )),
        Err(error) => AppError::Internal(format!(
            "hledger could not record which rows it had already taken, and {} could not be put \
             back ({}). The entries ARE in the journal and the de-duplication marker was NOT \
             updated, so importing {} again would add them a second time — check the end of the \
             journal before you do. hledger said:\n{complaint}",
            quoted(&request.journal_id),
            match error {
                VaultError::Changed { .. } => "it changed on disk after the import".to_string(),
                other => other.kind().to_string(),
            },
            quoted(&request.csv_path),
        )),
    }
}

/// A journal-tree file as UTF-8 with the revision of exactly those bytes. A
/// symlink at it is refused (kind `InvalidInput`), and non-UTF-8 content is
/// `InvalidData`, never a lossy decode.
fn read_text_pinned(vault: &dyn Vault, path: &VaultPath) -> std::io::Result<(String, Revision)> {
    let (bytes, revision) = vault.read_pinned(path, None)?;
    let text = String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    Ok((text, revision))
}

/// [`read_text_pinned`] without the revision.
fn read_text(vault: &dyn Vault, path: &VaultPath) -> std::io::Result<String> {
    read_text_pinned(vault, path).map(|(text, _)| text)
}

/// A `500` for a journal we could not read back. Only the kind, never the path.
fn journal_unreadable(error: std::io::Error) -> AppError {
    // A journal whose file provider has not downloaded it (iCloud Drive) is a
    // retryable `503` that says so, not an unexplained `500`.
    AppError::unless_not_downloaded(
        &error,
        AppError::Internal(format!("the journal could not be read: {}", error.kind())),
    )
}

/// The statement balance and the account it is a balance of, both validated, or
/// `None` when this request carried no balance at all.
fn assertion_fields(request: &WireDryRunRequest) -> Result<Option<(String, String)>, AppError> {
    let (Some(statement), Some(account)) = (&request.balance, &request.balance_account) else {
        return Ok(None);
    };
    Ok(Some((
        plain_field(statement, "statement balance")?,
        argument_field(account, "balance account")?,
    )))
}

/// The newest transaction date in `text`, as our own parser reads it.
fn newest_date(text: &str) -> Option<String> {
    ledgeline_core::parse_journal(text, "journal")
        .ok()?
        .transactions
        .into_iter()
        .map(|txn| txn.date)
        .max()
}

/// One assertion transaction, in the shape `hledger close --assert` produces —
/// **carrying its commodity**.
///
/// # Why the commodity is the whole of this function
///
/// `assets:bank:checking  0 = 2949.80` is not an assertion that the account
/// holds 2949.80 dollars. An amount with no commodity is an amount in the
/// *empty* commodity, so hledger reads that line as "the balance in commodity
/// `""` is 2949.80", computes 0, and the assertion fails — on the import that
/// wrote it and on every `hledger check` afterwards. Verified against hledger
/// 1.52, with the journal in `$` and `2949.80` typed into the form:
///
/// ```text
/// 4 |     assets:bank:checking               0 = 2949.80
/// Balance assertion failed in assets:bank:checking
/// In commodity ""  ... the asserted balance is: 2949.80
///                      but the calculated balance is: 0
/// ```
///
/// That is the trap
/// `rules/matching.rs` exists to score other people's rules files against —
/// arriving in output this module writes itself. A statement balance is typed by
/// hand into a form whose placeholder is `2945.05`, so a bare number is the
/// normal case rather than the exotic one.
///
/// So the commodity is resolved in this order:
///
/// 1. **what the user typed.** `$2949.80` is them being explicit and is used as
///    they wrote it, even if it disagrees with the journal — in which case
///    `hledger check` refuses it below and says so in its own words, which is
///    better than us quietly overriding what they asked for.
/// 2. **the commodity hledger computed for that account**, over the journal plus
///    the entries not yet in it. This is the journal's own commodity for the very
///    account being asserted, which is the only commodity the assertion could
///    hold in. A *bare* computed balance is an answer too, not a failure: a
///    journal that genuinely carries no commodity wants a bare assertion and
///    gets one.
/// 3. otherwise the assertion is **REFUSED**. A silently-wrong assertion is
///    worse than no assertion: it is one line, in a file the user did not write,
///    that fails every check from then on.
fn assertion_lines(
    date: &str,
    account: &str,
    statement: &Amount,
    computed: Option<&Amount>,
) -> Result<String, AppError> {
    let commodity = if statement.has_commodity() {
        statement
    } else {
        computed.ok_or_else(|| {
            AppError::BadRequest(
                "Ledgeline could not tell which currency this balance is in, so it did not write \
                 an assertion: hledger has no balance for that account to take one from. An \
                 amount with no currency asserts a balance in a currency of its own, which would \
                 fail every later `hledger check`. Type the balance with its symbol (for example \
                 `$2945.05`), or check the account name."
                    .to_string(),
            )
        })?
    };
    let sign = if statement.negative { "-" } else { "" };
    let asserted = commodity.wrap(&format!("{sign}{}", statement.number));
    // `0` as the posting amount is what `hledger close --assert` writes: the
    // transaction balances trivially. It carries the commodity too, so the
    // posting and its assertion are amounts in the same one.
    Ok(format!(
        "{date} assert balances  ; assert:\n    {account}    {} = {asserted}\n",
        commodity.wrap("0")
    ))
}

/// The assertion transaction this request asks for, decided against the journal
/// **as it will stand** once `proposed` is part of it.
///
/// `proposed` is the entries that are not in the file yet: the dry-run's own
/// stdout when this runs before the import, and empty afterwards. Both the date
/// and the commodity are read from that combined view, so the pre-flight check
/// and the write produce the same transaction rather than two that could differ.
///
/// The date is the newest transaction date rather than today's: the assertion is
/// a statement about the balance *after everything in this file*, and taking it
/// from the data makes the write deterministic and the test for it stable.
///
/// # The one place the TARGET is read on purpose
///
/// The date comes from `plan.target`, not from the root, and that is not the
/// oversight the rest of this module was. The assertion is appended to the
/// target, so it is dated after the target's own last entry; and the root of a
/// split layout holds no transactions at all, so asking it for a newest date
/// would refuse every assertion in exactly the layouts this fix is about. The
/// *commodity* and the check still come from the root, via [`verify_balance`]
/// and [`check_assertion`], because those are balance questions and the date is
/// not.
fn plan_assertion(
    plan: &Plan,
    request: &WireDryRunRequest,
    proposed: &str,
) -> Result<Option<String>, AppError> {
    let Some((statement, account)) = assertion_fields(request)? else {
        return Ok(None);
    };
    let text =
        read_text(&**plan.location.vault(), &plan.target_path).map_err(journal_unreadable)?;
    let date = newest_date(&format!("{text}\n{proposed}")).ok_or_else(|| {
        AppError::BadRequest(
            "a balance assertion needs at least one transaction to be dated after".to_string(),
        )
    })?;
    let typed = split_amount(&statement).ok_or_else(|| {
        AppError::BadRequest(format!(
            "{} is not a balance Ledgeline can assert: it must be one amount, written with `.` for \
             the decimal point",
            quoted(&statement)
        ))
    })?;
    let computed = verify_balance(&plan.hledger, &plan.root_journal, proposed, &account)?
        .as_deref()
        .and_then(split_amount);
    assertion_lines(&date, &account, &typed, computed.as_ref()).map(Some)
}

/// Put `assertion` to `hledger check` as ONE journal — the **root**, the entries
/// not yet in it, and the assertion — by the same one-`-f` mechanism
/// [`verify_balance`] uses, never two `-f` flags (fact 3).
///
/// The root for the same reason `verify_balance` uses it: an assertion is a
/// claim about a balance, and a balance is a property of the tree. Checking it
/// against the target alone refused correct statement balances outright in any
/// split layout — the fragment's own start-of-year assertion fails there first,
/// and the user is told their number is wrong when hledger never got as far as
/// looking at it.
///
/// No `--ignore-assertions` here, obviously: evaluating an assertion is the
/// entire job. That it can be evaluated *truthfully* is what reading the root
/// buys.
///
/// `Ok(None)` means it holds. `Ok(Some(stderr))` means hledger refused it and
/// carries its own words, redacted; the caller phrases what that cost.
fn check_assertion(
    plan: &Plan,
    proposed: &str,
    assertion: &str,
) -> Result<Option<String>, AppError> {
    let output = run(
        plan.hledger
            .invoke(["-f", "-", "check"])
            .stdin(
                concatenated(&plan.root_journal, &format!("{proposed}\n{assertion}")).into_bytes(),
            )
            .timeout(BALANCE_TIMEOUT),
        "check the statement balance",
    )?;
    Ok((!output.success()).then(|| plan.redactor.apply(&output.stderr_lossy())))
}

/// Refuse a statement balance that would not hold — **before anything at all is
/// written**.
///
/// This runs against the dry-run's own proposed entries, which are exactly what
/// the real import is about to append, so it can answer the question the commit
/// used to answer only afterwards: the import was applied and *then* the
/// assertion failed, leaving the client an error and the journal changed. That
/// is honest but not recoverable in one click. Here the whole commit is
/// all-or-nothing for the failure users actually hit — a mistyped balance —
/// while [`write_assertion`] still re-checks the exact bytes it appends, because
/// what makes it safe to write is that hledger agreed to *that text*.
fn preflight_assertion(plan: &Plan, request: &WireDryRunRequest) -> Result<(), AppError> {
    if assertion_fields(request)?.is_none() {
        return Ok(());
    }
    let (latest_vault, latest_dir) = plan.latest_dir();
    let staged = plan
        .staged
        .run(
            RUN_WITH_LATEST,
            &plan.csv_name,
            Some((latest_vault, &latest_dir)),
            plan.skip,
        )
        .map_err(stage_failed)?;
    let output = run(
        import_invocation(
            &plan.hledger,
            &plan.target,
            &plan.rules,
            &staged,
            &plan.aliases.merged,
            ImportRun::Preview,
        ),
        "preview the import",
    )?;
    // A dry-run hledger refuses means the real import is about to refuse for the
    // same reason, and its message is the one that names the offending row.
    // Nothing has been written either way, so let it speak.
    if !output.success() {
        return Ok(());
    }
    let entries = output.stdout_lossy();
    let Some(assertion) = plan_assertion(plan, request, &entries)? else {
        return Ok(());
    };
    match check_assertion(plan, &entries, &assertion)? {
        None => Ok(()),
        Some(stderr) => Err(AppError::BadRequest(format!(
            "the statement balance does not match what this import would produce, so NOTHING was \
             written — not the CSV, not the journal. hledger said:\n{}",
            crate::error::tool_output_tail(&stderr)
        ))),
    }
}

/// Append the statement balance as an assertion transaction.
///
/// **Verified before it is written**, not after: the exact transaction is handed
/// to `hledger check` on stdin, concatenated with the journal. So a balance that
/// does not reconcile leaves the journal exactly as the import produced it,
/// rather than gaining a line that makes every subsequent `hledger check` fail.
/// [`preflight_assertion`] has normally refused already, before the import ran at
/// all; this is what guarantees the property for the bytes that actually land.
///
/// Pinned to `current`, the journal exactly as the import left it, so the
/// assertion is never appended through a swapped-in link or onto an edit the
/// check above did not see.
fn write_assertion(
    plan: &Plan,
    request: &WireDryRunRequest,
    current: &Revision,
) -> Result<(), AppError> {
    let Some(assertion) = plan_assertion(plan, request, "")? else {
        return Ok(());
    };
    if let Some(stderr) = check_assertion(plan, "", &assertion)? {
        return Err(AppError::BadRequest(format!(
            "the statement balance does not match the journal, so no assertion was written. The \
             import itself was applied. hledger said:\n{}",
            crate::error::tool_output_tail(&stderr)
        )));
    }

    let vault = plan.location.vault();
    let text = read_text(&**vault, &plan.target_path).map_err(journal_unreadable)?;
    let separator = if text.ends_with('\n') { "\n" } else { "\n\n" };
    let added = in_journal_terminator(text.as_bytes(), &format!("{separator}{assertion}"));
    vault
        .replace(
            &plan.target_path,
            format!("{text}{added}").as_bytes(),
            current,
        )
        .map(|_| ())
        .map_err(|error| match error {
            VaultError::Changed { .. } => AppError::Conflict(
                "the journal changed on disk after the import landed, so the balance assertion \
                 was not written. The import itself was applied."
                    .to_string(),
            ),
            other => AppError::Internal(format!(
                "the balance assertion could not be written: {}. The import itself was applied.",
                other.kind()
            )),
        })
}

/// `POST /api/import/sort` — the confirmed format-preserving re-sort.
///
/// Offered only after a commit reported `inOrder: false`, and re-planned here:
/// [`sort::apply`] recomputes the sort from the text it is handed and refuses if
/// it does not match the plan, so the bytes written are always the sort of the
/// file as it stands.
pub(crate) async fn sort_journal(
    State(state): State<AppState>,
    payload: Result<Json<WireSortRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(crate::error::editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || run_sort(&state, &request)).await?;
    Ok(no_store(body))
}

/// The whole of `sort`, synchronously.
fn run_sort(state: &AppState, request: &WireSortRequest) -> Result<WireSorted, AppError> {
    let location = books(state, "journal", &request.journal_id)?;
    let (journal_path, _) = resolve_journal(state, &location, &request.journal_id)?;
    let moved = sort_in_place(&**location.vault(), &journal_path, &request.journal_id)?;
    if moved > 0
        && let Some(Err(error)) = state.reopen_editor()
    {
        eprintln!("ledgeline: the journal could not be re-read after a sort: {error}");
    }
    Ok(WireSorted { moved })
}

/// Re-sort the journal file at `journal_path` in place ([`sort::plan`] then
/// [`sort::apply`]) and return how many transactions moved; `0`, with
/// nothing written, when it is already in order. `journal_id` names the file
/// in errors. The caller re-opens the editor.
///
/// What [`run_sort`] does once confirmed, and what an import does on its own
/// when `autoSortJournal` is on.
pub(crate) fn sort_in_place(
    vault: &dyn Vault,
    journal_path: &VaultPath,
    journal_id: &str,
) -> Result<usize, AppError> {
    let (text, pin) = read_text_pinned(vault, journal_path).map_err(journal_unreadable)?;
    let plan = sort::plan(&text).map_err(|error| AppError::BadRequest(error.to_string()))?;
    if plan.unchanged {
        return Ok(0);
    }
    let sorted =
        sort::apply(&text, &plan).map_err(|error| AppError::BadRequest(error.to_string()))?;
    // Pinned to the identity and bytes just planned from: never through a link
    // swapped in since, never over an edit saved since.
    vault
        .replace(journal_path, sorted.as_bytes(), &pin)
        .map_err(|error| match error {
            VaultError::Changed { .. } => AppError::Conflict(format!(
                "{} changed on disk while it was being re-sorted, so nothing was changed. Reload \
                 and try again.",
                quoted(journal_id),
            )),
            other => AppError::Internal(format!(
                "{} could not be re-sorted: {}. Nothing was changed.",
                quoted(journal_id),
                other.kind()
            )),
        })?;
    Ok(plan.moves.len())
}

// ===========================================================================
// The command line: one builder, two ends
// ===========================================================================
//
// `ledgeline import` runs an import without a browser, and the dry-run panel
// shows the invocation that would reproduce what is on screen. Those are the two
// ends of one thing, and the failure mode worth designing against is that they
// DRIFT — a displayed command that quietly does something else is worse than no
// command at all, because it is copied into a script and trusted.
//
// So there is exactly one function that knows which flag carries which handle
// ([`cli_argv`]), and exactly one definition of what those flags are
// ([`CliImport`], a `clap` derive). The renderer emits an argv; `clap` parses an
// argv; `a_rendered_command_round_trips_through_clap` runs the first into the
// second. Neither side hand-writes the other's list.

/// One `ledgeline import` run, as the set of choices that define it.
///
/// The handles are the **relative** ones the request already carries — the same
/// strings `Plan::resolve` resolved — never absolute paths. That is the
/// no-path-disclosure rule applied to a new string on the
/// wire, and it is also what makes the rendered command runnable: the CLI
/// resolves its paths against the process's working directory, so the command
/// reproduces this run when it is run from the journal's own directory, which is
/// what the panel tells the user.
struct CliRun<'a> {
    /// The statement file, by the name it arrived under — see
    /// [`Stage::upload_name`]. It is the one thing here that names a file
    /// outside the journal's tree, and the only honest answer available: a
    /// dropped upload has a name, not a location.
    input: &'a str,
    /// Which statement of a multi-statement `input` (zero-based), or `None`
    /// when it holds one — see [`Stage::statement`]. Rendered 1-based, as
    /// `--statement` takes it.
    statement: Option<usize>,
    /// The four handles plus the balance, exactly as resolved.
    plan: &'a WireDryRunRequest,
    /// The root journal's handle, and `None` when it IS the file being written
    /// to. Omitted in that case because `--root-journal 2026.journal -j
    /// 2026.journal` is noise, and because the flag's default is precisely that.
    root_journal: Option<&'a str>,
    write_assertion: bool,
    sort: bool,
    dry_run: bool,
    /// How many review overrides the screen's import carries.
    /// They have no command-line spelling, so a non-zero count is reported
    /// beside the command rather than in it — see [`cli_note`].
    reviewed_edits: usize,
}

/// The argument vector that reproduces `run`, `ledgeline` first.
///
/// **The single source of truth for the flag mapping.** It is what
/// [`cli_invocation`] renders for the screen and what the round-trip test feeds
/// back through `clap`; nothing else anywhere builds an import command line.
///
/// Unquoted, deliberately: this is an argv, the shape `Command::args` takes,
/// where a quote would become part of the file name. Quoting belongs to the
/// display string alone — see [`shell_quote`].
fn cli_argv(run: &CliRun<'_>) -> Vec<String> {
    let mut argv: Vec<String> = ["ledgeline", "import"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let mut push = |flag: &str, value: &str| {
        argv.push(flag.to_string());
        argv.push(value.to_string());
    };
    push("-i", run.input);
    if let Some(statement) = run.statement {
        push("--statement", &(statement + 1).to_string());
    }
    push("-o", &run.plan.csv_path);
    push("-r", &run.plan.rules_id);
    push("-j", &run.plan.journal_id);
    if let Some(root) = run.root_journal {
        push("--root-journal", root);
    }
    if let Some(balance) = run.plan.balance.as_deref() {
        push("--balance", balance);
    }
    if let Some(account) = run.plan.balance_account.as_deref() {
        push("--balance-account", account);
    }
    for (chosen, flag) in [
        (run.write_assertion, "--write-assertion"),
        (run.sort, "--sort"),
        (run.dry_run, "--dry-run"),
    ] {
        if chosen {
            argv.push(flag.to_string());
        }
    }
    argv
}

/// [`cli_argv`] as one line a person can copy into a shell.
fn cli_invocation(run: &CliRun<'_>) -> String {
    cli_argv(run)
        .iter()
        .map(|argument| shell_quote(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One argument, safe to paste into a POSIX shell.
///
/// Single quotes rather than backslashes because inside `'…'` a shell
/// reinterprets **nothing at all**, so one rule covers spaces, `;`, `$`, `*` and
/// everything else in one go. The apostrophe is the sole exception — it cannot
/// appear inside its own quoting — and the standard spelling for it is to close
/// the quote, escape a bare `'`, and reopen.
///
/// Left bare when there is nothing to protect, so an ordinary handle reads as
/// itself: a command line decorated with quotes it does not need looks like it
/// is hiding something.
fn shell_quote(argument: &str) -> String {
    /// Characters a shell leaves entirely alone, and which therefore need no
    /// quoting. Conservative on purpose — anything not on this list is quoted,
    /// so a character nobody thought about is safe by default rather than
    /// dangerous by default.
    fn is_bare(c: char) -> bool {
        c.is_ascii_alphanumeric() || "._-/:=+,@".contains(c)
    }
    if !argument.is_empty() && argument.chars().all(is_bare) {
        return argument.to_string();
    }
    format!("'{}'", argument.replace('\'', r"'\''"))
}

// ===========================================================================
// `ledgeline import` — the same import, without a browser
// ===========================================================================

/// The flags `ledgeline import` takes.
///
/// **Also the type the runner is handed**, rather than a parallel struct the
/// binary would have to copy into: one definition means the flags a user can
/// type and the choices a run can make are provably the same list.
///
/// Every path is an ordinary filesystem path, resolved against the process's
/// working directory exactly as any other command-line tool resolves one. They
/// are turned into the journal-relative handles the engine works in by
/// [`run_cli_import`], through the *same* resolution the HTTP routes use — the
/// journal target list and the rules discovery scan — so the CLI can name
/// exactly the files the screen can and no others.
#[derive(clap::Args, Debug, Clone)]
pub struct CliImport {
    /// The statement to import: CSV/TSV, OFX/QFX/QBO, a spreadsheet, a
    /// QuickBooks Online "Journal" report export, or a QIF/QMTF file. Which
    /// one is decided by the file's own bytes and name
    /// ([`ledgeline_core::book_import::detect_and_parse`]) — the exact same
    /// check the screen's upload makes — not by `--output`/`--rules` being
    /// present or absent.
    #[arg(short = 'i', long)]
    input: PathBuf,

    /// Which account to import from a file that holds several — a "download
    /// all accounts" `.qbo`/`.ofx` — counting from 1 in file order. The first
    /// when omitted. Each account is its own import, with its own rules file
    /// and its own `--output`.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    statement: Option<u64>,

    /// Where to keep the converted CSV. Must be inside the journal's own
    /// directory, and is also the file `hledger` keys its de-duplication state
    /// to, so re-importing the same statement later needs the same `--output`.
    ///
    /// **Required** for a CSV/OFX/spreadsheet `--input`; **refused** for a
    /// QuickBooks Journal export, which never produces an intermediate CSV
    /// at all. `Option` rather than a plain required path because which rule
    /// applies is decided by the file's *content*, which `clap` cannot see
    /// while parsing arguments — see `cli_import`'s own docs.
    #[arg(short = 'o', long)]
    output: Option<PathBuf>,

    /// The hledger CSV rules file to import with.
    ///
    /// **Required**/**refused** on exactly the same terms as `--output` — see
    /// that field's own docs.
    #[arg(short = 'r', long)]
    rules: Option<PathBuf>,

    /// The journal file to append the imported transactions to.
    #[arg(short = 'j', long)]
    journal: PathBuf,

    /// The journal to reckon balances against — the root that `include`s
    /// `--journal`. Defaults to `--journal` itself, which is right for a
    /// single-file journal and wrong for every split one.
    #[arg(long)]
    root_journal: Option<PathBuf>,

    /// The statement's closing balance, which may be negative. The import is
    /// REFUSED if the journal does not reconcile to it.
    ///
    /// **Refused** for a QuickBooks Journal export: that format has no single
    /// statement-closing balance to reconcile against, since one export can
    /// write into several accounts across several files in one run.
    // `allow_hyphen_values` because **a credit-card statement balance is
    // negative**, and without it `--balance -3238.65` is read as the unknown
    // flag `-3` — which would make this option unusable for exactly the accounts
    // people most want to reconcile. The same case `plain_field` permits a
    // leading `-` for. Found by the round-trip test rather than by inspection,
    // which is what that test is for. A `//` comment, not a `///` one: this is
    // an argument to the next maintainer, not to someone reading `--help`.
    #[arg(long, allow_hyphen_values = true, requires = "balance_account")]
    balance: Option<String>,

    /// The account `--balance` is a balance of.
    #[arg(long, requires = "balance")]
    balance_account: Option<String>,

    /// Write `--balance` into the journal as a balance assertion.
    #[arg(long, requires = "balance")]
    write_assertion: bool,

    /// Re-sort the journal into date order afterwards, if the import left it out
    /// of order.
    #[arg(long)]
    sort: bool,

    /// Report what would be imported and write nothing at all.
    #[arg(long)]
    dry_run: bool,

    /// QuickBooks Journal exports only: overwrite transactions already
    /// imported (matched by `id:`) that the export now shows differently,
    /// instead of only reporting them. Each keeps its own status, code,
    /// secondary date and header comment. Off by default, because a
    /// difference usually means you fixed the transaction up by hand.
    #[arg(long)]
    update_changed: bool,

    /// QuickBooks Journal exports only: `keep` writes QuickBooks' own account
    /// names (made safe to write) and declares each with a type; `rename`
    /// maps each through the journal's aliases. Defaults to whichever the
    /// journal already uses, and to `keep` for a ledger with no transactions.
    #[arg(long, value_parser = ["keep", "rename"])]
    names: Option<String>,

    /// QuickBooks Journal exports only: QuickBooks' Account List report
    /// (Reports → Account List → Export, a workbook or a CSV). Its types,
    /// detail types and descriptions declare the accounts the import adds:
    /// with `--names keep`, every kept account it names; with `--names
    /// rename`, every NEW account an alias maps to. Accounts already declared
    /// are never redeclared.
    #[arg(long)]
    account_list: Option<PathBuf>,
}

impl CliImport {
    /// The journal to OPEN: the root of the `include` tree this import is
    /// reckoned against, which is `--journal` itself unless `--root-journal`
    /// says otherwise.
    ///
    /// The binary needs this before the runner exists — it is what the
    /// [`AppState`] is built from — so the defaulting rule lives here rather
    /// than being spelled out at the one call site that would then own it.
    #[must_use]
    pub fn root_journal_path(&self) -> &Path {
        self.root_journal.as_deref().unwrap_or(&self.journal)
    }
}

/// What a `ledgeline import` run did.
///
/// Everything the binary needs for stdout and an exit code, and nothing about
/// how it is printed — the rendering is `main.rs`'s, so this crate never decides
/// what a terminal looks like.
#[derive(Debug, Clone)]
pub struct CliImportReport {
    /// The `ledgeline import …` line that reproduces this run, from the same
    /// builder the dry-run panel shows. Echoed so a log of a scripted run says
    /// what it did in a form that can be re-run.
    pub command: String,
    /// hledger's own status line for the preview.
    pub status: String,
    /// Transactions the preview proposed.
    pub count: usize,
    /// The statement-balance reconciliation, when one was asked for.
    pub balance: Option<String>,
    /// `None` on `--dry-run`, where the whole point is that there is nothing to
    /// report because nothing was written.
    pub written: Option<CliImportWritten>,
}

/// What a committing run actually wrote.
#[derive(Debug, Clone)]
pub struct CliImportWritten {
    /// The CSV's handle, relative to the journal's directory.
    pub csv: String,
    /// The journal's handle, likewise.
    pub journal: String,
    /// Transactions appended.
    pub imported: usize,
    /// The journal is in date order after the import.
    pub in_order: bool,
    /// Transactions a `--sort` (or the `autoSortJournal` preference) moved,
    /// or `None` when neither asked for one.
    pub sorted: Option<usize>,
}

/// What one `ledgeline import` run did — the CSV/OFX/spreadsheet path or the
/// QuickBooks Journal one, whichever [`ledgeline_core::qb_journal::detect`]
/// picked (see `cli_import`'s own docs).
///
/// An enum rather than one struct wide enough for both: [`CliImportReport`]'s
/// `balance`/`status` and [`CliImportWritten`]'s `csv` name concepts (a
/// single statement balance, an intermediate CSV file) a QuickBooks Journal
/// import has none of, and [`CliQbReport`]'s `new`/`unchanged`/`conflicting`
/// id-match counts have no CSV-path analogue either — forcing the two shapes
/// together would leave fields on one variant or the other that can never be
/// populated, which is exactly the "the type can express a state that cannot
/// happen" gap this codebase's own conventions warn against. `main.rs`
/// matches on this to pick which fields to print, the same way it already
/// decides everything else about rendering.
#[derive(Debug, Clone)]
pub enum CliRunReport {
    Csv(CliImportReport),
    QbJournal(CliQbReport),
}

/// What a `ledgeline import` run against a QuickBooks Journal export did —
/// the QuickBooks-Journal analogue of [`CliImportReport`]/[`CliImportWritten`],
/// not a reuse of either (see [`CliRunReport`]'s own docs for why).
#[derive(Debug, Clone)]
pub struct CliQbReport {
    /// The `ledgeline import …` line that reproduces this run. Built by
    /// [`qb_cli_invocation`], the QuickBooks-Journal analogue of
    /// [`cli_invocation`] — this format has no rules file, CSV destination,
    /// or balance to name, so it is not that function called with blanks.
    pub command: String,
    /// Transactions the parse found, before id-based dedup against the
    /// journal.
    pub transaction_count: usize,
    pub posting_count: usize,
    /// hledger date-format directive the parser guessed, e.g. `%-m/%-d/%Y`.
    pub date_format: String,
    /// `true` when another format in the catalogue reads the same sample
    /// dates — see [`ledgeline_core::qb_journal::QbJournal::date_format`]'s
    /// own docs. Surfaced, not resolved: there is nothing to resolve it with
    /// at this layer, same as the GUI's own panel.
    pub date_format_ambiguous: bool,
    /// Ids not already in the journal — what a commit would write.
    pub new: usize,
    /// Ids already in the journal, identical to the freshly-parsed
    /// transaction — skipped, not re-written.
    pub unchanged: usize,
    /// Ids already in the journal but differing from the freshly-parsed
    /// transaction — a hand-edit outranks a re-download, so these are never
    /// overwritten (see `qb_journal_api`'s own docs).
    pub conflicting: usize,
    /// One entry per conflicting id, in export order, naming what differs.
    pub conflicts: Vec<CliQbConflict>,
    /// `--update-changed` was given.
    pub update_changed: bool,
    /// How many of `conflicts` `--update-changed` would replace: an id
    /// carried by more than one transaction, or one differing only in what an
    /// update keeps (status, code, secondary date, header comment), is not.
    pub updatable: usize,
    /// `keep` or `rename`: how the run named accounts.
    pub names: &'static str,
    /// The `--account-list` given, and how it lines up with the export.
    pub account_list: Option<CliQbList>,
    /// Accounts declared (or, on `--dry-run`, to be declared).
    pub declared: Vec<String>,
    /// Existing declarations given the list's missing tags (or to be).
    pub tagged: Vec<String>,
    /// Accounts the declare step left alone, and why.
    pub left_alone: Vec<(String, String)>,
    /// `None` on `--dry-run`.
    pub written: Option<CliQbWritten>,
}

/// An `--account-list`, read.
#[derive(Debug, Clone)]
pub struct CliQbList {
    /// How many accounts it names.
    pub accounts: usize,
    /// List accounts the export never posts to (nor under).
    pub unused: usize,
    /// Export accounts the list doesn't name.
    pub missing: Vec<String>,
}

/// One id the journal already holds, differently from the export.
#[derive(Debug, Clone)]
pub struct CliQbConflict {
    /// QuickBooks' own Trans #.
    pub id: String,
    /// Every disagreement, in field order (see `reimport::classify`).
    pub diffs: Vec<ledgeline_core::reimport::FieldDiff>,
}

/// What a committing QuickBooks Journal run actually wrote.
#[derive(Debug, Clone)]
pub struct CliQbWritten {
    /// Every `include`d file the write actually touched, relative handles.
    /// Plural, unlike [`CliImportWritten::journal`]: `InsertPosition::
    /// DateOrdered` can route a multi-year import's rows into more than one
    /// file — see `qb_journal_api`'s module docs.
    pub journals: Vec<String>,
    /// Transactions appended — every `new` id from [`CliQbReport`] is
    /// written; every `unchanged` one never is.
    pub imported: usize,
    /// Conflicting transactions replaced with the export's version; `0`
    /// without `--update-changed`.
    pub updated: usize,
    /// Every touched file is in date order after the import (and after a
    /// `--sort`, if one was asked for and needed).
    pub in_order: bool,
    /// Transactions a `--sort` (or the `autoSortJournal` preference) moved,
    /// summed across every file it touched, or `None` when neither asked for
    /// one.
    pub sorted: Option<usize>,
}

/// Run one non-interactive import against `state`.
///
/// # Why this reuses the HTTP routes' own functions
///
/// It stages the file through [`stage_upload`] and then calls
/// [`run_dry_run`]/[`run_commit`]/[`run_sort`] — the very functions the axum
/// handlers call, with the very request types they deserialize. Nothing about
/// the import sequence is re-implemented here, and there is no second code path
/// that could import differently: `docs/development/imports-internals.md` describes one pipeline, and
/// this is a second caller of it rather than a second copy of it. In particular
/// every hledger subprocess still goes through `ledgeline_core::hledger`, which
/// stays the only module that may spawn one.
///
/// The only genuinely new work is turning command-line **paths** into the
/// journal-relative **handles** the engine speaks, and it is done by asking the
/// same two scans the routes ask.
///
/// # No write mutex, and why that is not an omission
///
/// The `commit` and `sort` handlers take `AppState::import_writes` because two
/// concurrent HTTP requests can reach them and would interleave hledger's
/// appends. This process has one import in it and no socket, so there is no
/// second writer to serialize against and the guard would only ever be
/// uncontended. Two `ledgeline import` processes racing on one journal are not
/// covered by an in-process mutex in either design.
///
/// # The dry run always happens
///
/// Even for a committing run, which costs one extra `hledger import --dry-run`.
/// It buys two things worth more than the subprocess: the report says what is
/// about to happen in the same words the screen would, and a `--balance` that
/// does not reconcile can refuse **before** anything is written. A script has
/// nobody to look at a red number and decide.
///
/// # Detection decides the branch, not a flag
///
/// `--input`'s bytes are sniffed with [`ledgeline_core::qb_journal::detect`]
/// — the exact same check `stage_upload` runs for the GUI — right after they
/// are read, and that decides which of [`cli_import_csv`]/
/// [`cli_import_qb_journal`] handles the rest of the run. There is
/// deliberately no `--quickbooks-journal` flag: that would be a second way to
/// say what a byte-sniff already says reliably (proven accurate over the
/// whole fixture corpus, including a deliberate near-miss export — see
/// `ledgeline_core::qb_journal`'s own module docs), and CLI/GUI detection
/// diverging is exactly what this rule exists to prevent.
///
/// `--output`/`--rules` are therefore [`Option`] on [`CliImport`] rather than
/// plain required paths: `clap` cannot see the file's content while parsing
/// arguments, so it cannot enforce "required for CSV, refused for QuickBooks
/// Journal" itself. Both branch functions re-check this at runtime, right
/// after detection, in the first few lines of their own bodies.
///
/// # Errors
///
/// One sentence, ready to print. The engine's own [`AppError`] is deliberately
/// not exposed: its variants are HTTP conditions, which a command line has no
/// use for, and its `Display` is already the sentence a person needs.
pub fn run_cli_import(state: &AppState, args: &CliImport) -> Result<CliRunReport, String> {
    cli_import(state, args).map_err(|error| error.to_string())
}

// ===========================================================================
// Bank sync: the same import, headless, from a CSV Ledgeline wrote
// ===========================================================================

/// One headless import of a sync CSV: the four handles a dry run takes.
///
/// Bank sync imports through exactly this pipeline — stage, [`run_dry_run`],
/// [`run_commit`] — as [`run_cli_import`] does, with the very request types
/// the routes deserialize, so a synced row lands exactly as the same CSV
/// imported by hand would. Nothing here re-implements the import.
pub(crate) struct HeadlessImport {
    pub(crate) stage_id: String,
    pub(crate) rules_id: String,
    pub(crate) csv_path: String,
    pub(crate) journal_id: String,
}

impl HeadlessImport {
    fn request(&self) -> WireDryRunRequest {
        WireDryRunRequest {
            stage_id: self.stage_id.clone(),
            rules_id: self.rules_id.clone(),
            csv_path: self.csv_path.clone(),
            journal_id: self.journal_id.clone(),
            balance: None,
            balance_account: None,
            overrides: Vec::new(),
        }
    }
}

/// What a headless dry run proposed.
pub(crate) enum HeadlessPreview {
    /// hledger's proposal: the entries the commit would append, and how many.
    Proposed { count: usize, entries: String },
    /// hledger refused (most often the rules file); its stderr, redacted.
    Failed { stderr: String },
}

/// Stage `csv` (already a header-plus-rows CSV Ledgeline wrote) under the
/// display name `name`. Unlike an upload there is nothing to detect or
/// convert, and no candidate rules files to rank: the account's rules file is
/// already chosen.
pub(crate) fn stage_headless(state: &AppState, name: &str, csv: &str) -> Result<String, AppError> {
    state
        .stages()
        .put_headless(csv, name)
        .map(|(id, _)| id.as_str().to_string())
        .map_err(|error| {
            AppError::Internal(format!("could not stage the sync CSV: {}", error.kind()))
        })
}

/// Stage a statement file the user saved (a watched source's CSV) exactly as
/// the drop zone stages an upload: detected and converted, its first
/// statement chosen. Answers the stage id.
pub(crate) fn stage_headless_upload(
    state: &AppState,
    name: &str,
    bytes: &[u8],
) -> Result<String, AppError> {
    stage_upload(state, name, bytes, 0).map(|staged| staged.stage_id)
}

/// [`run_dry_run`] for a headless import.
pub(crate) fn headless_dry_run(
    state: &AppState,
    import: &HeadlessImport,
) -> Result<HeadlessPreview, AppError> {
    Ok(match run_dry_run(state, &import.request())? {
        WireDryRun::Proposed(proposal) => HeadlessPreview::Proposed {
            count: proposal.count,
            entries: proposal.entries,
        },
        WireDryRun::Failed(failed) => HeadlessPreview::Failed {
            stderr: failed.failed.stderr,
        },
    })
}

/// [`run_commit`] for a headless import: how many transactions it appended.
/// The caller holds `AppState::import_writes`.
pub(crate) fn headless_commit(
    state: &AppState,
    import: &HeadlessImport,
) -> Result<usize, AppError> {
    run_commit(
        state,
        &WireCommitRequest {
            plan: import.request(),
            write_assertion: false,
            journal_edits: Vec::new(),
        },
    )
    .map(|commit| commit.imported)
}

/// [`run_cli_import`], in the crate's own error type.
fn cli_import(state: &AppState, args: &CliImport) -> Result<CliRunReport, AppError> {
    // The journal this process was opened with — `--root-journal`, or `--journal`
    // when it was not given. `main_journal`'s own 404 is not used here: its
    // wording is for a caller that supplied a handle, and this state was built
    // from a parsed journal file, so an empty source list is impossible rather
    // than merely unlikely.
    let location = state
        .snapshot()
        .storage()
        .ok_or_else(|| AppError::Internal("this process has no journal open".to_string()))?;
    // A command line names files by path, so this is a desktop-only door: the
    // root journal's real path is what `--root-journal` defaults to.
    let root_journal = native(&location, location.main())?;

    // Layer 2/3 resolution, through the SAME scan the routes use: a path that
    // does not name a file the engine already knows about cannot be imported to,
    // whichever door it arrives at, and whichever branch below handles it.
    let journal_id = cli_journal_id(state, &location, &args.journal)?;
    let root_id = cli_journal_id(state, &location, &root_journal)?;

    // The upload, read the way the browser's drop reads it — before either
    // branch is chosen, because which one applies is a question about these
    // bytes (see this function's own docs on detection).
    let name = cli_upload_name(&args.input)?;
    let unreadable = |error: std::io::Error| {
        AppError::BadRequest(format!(
            "{} could not be read: {}",
            quoted(&args.input.display().to_string()),
            error.kind()
        ))
    };
    // Bounded at the read, as the route's body limit bounds the upload: one byte
    // past the cap is enough to refuse it, and a multi-gigabyte file is never
    // pulled into memory just to be told it is too big.
    let cap = u64::try_from(stage::MAX_UPLOAD_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    std::fs::File::open(&args.input)
        .map_err(unreadable)?
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() > stage::MAX_UPLOAD_BYTES {
        return Err(AppError::BadRequest(format!(
            "this file is larger than the {} MiB import limit",
            stage::MAX_UPLOAD_BYTES / (1024 * 1024)
        )));
    }

    if let Some(parsed) = detect_book(&name, &bytes) {
        return cli_import_qb_journal(state, args, parsed?, &name, &journal_id, &root_id)
            .map(CliRunReport::QbJournal);
    }
    cli_import_csv(state, args, &location, &journal_id, &root_id, &name, &bytes)
        .map(CliRunReport::Csv)
}

/// The CSV/OFX/spreadsheet branch of [`cli_import`] — everything
/// `cli_import` did before the QuickBooks branch was added, unchanged in
/// behavior.
#[allow(clippy::too_many_arguments)]
fn cli_import_csv(
    state: &AppState,
    args: &CliImport,
    location: &Arc<JournalLocation>,
    journal_id: &str,
    root_id: &str,
    name: &str,
    bytes: &[u8],
) -> Result<CliImportReport, AppError> {
    // `-o`/`-r` are required here, exactly as they always were — re-checked
    // at runtime now that `clap` cannot enforce it statically (see
    // `CliImport`'s own field docs and `cli_import`'s "Detection decides the
    // branch" section).
    let mut missing = Vec::new();
    if args.output.is_none() {
        missing.push("--output");
    }
    if args.rules.is_none() {
        missing.push("--rules");
    }
    if !missing.is_empty() {
        return Err(AppError::BadRequest(format!(
            "{} required: this input is not a QuickBooks Journal or QIF export, so it needs a \
             CSV destination and a rules file, like every other import.",
            missing_sentence(&missing),
        )));
    }
    if args.names.is_some() || args.account_list.is_some() {
        return Err(AppError::BadRequest(
            "--names and --account-list only apply to a QuickBooks Journal export; this input \
             is not one, and its accounts come from the rules file."
                .to_string(),
        ));
    }
    if args.update_changed {
        return Err(AppError::BadRequest(
            "--update-changed only applies to a QuickBooks Journal or QIF export; this input is \
             not one, and a CSV import never overwrites a transaction it already holds."
                .to_string(),
        ));
    }
    let output = args.output.as_deref().expect("checked above");
    let rules = args.rules.as_deref().expect("checked above");

    let discovery = rules::discover_in(Arc::clone(location.vault()), location.main());
    let rules_id = cli_rules_id(&discovery, location, rules)?;
    let csv_path = cli_csv_path(location, output)?;

    let statement = args
        .statement
        .map_or(0, |n| usize::try_from(n - 1).unwrap_or(usize::MAX));
    let staged = stage_upload(state, name, bytes, statement)?;
    let chosen = (!staged.statements.is_empty()).then_some(staged.statement_index);

    let request = WireDryRunRequest {
        stage_id: staged.stage_id,
        rules_id,
        csv_path,
        journal_id: journal_id.to_string(),
        balance: args.balance.clone(),
        balance_account: args.balance_account.clone(),
        // A command line has no review step.
        overrides: Vec::new(),
    };
    let command = cli_invocation(&CliRun {
        input: name,
        statement: chosen,
        plan: &request,
        root_journal: (root_id != request.journal_id).then_some(root_id),
        write_assertion: args.write_assertion,
        sort: args.sort,
        dry_run: args.dry_run,
        reviewed_edits: 0,
    });

    let (count, status, balance) = match run_dry_run(state, &request)? {
        WireDryRun::Failed(failed) => {
            return Err(AppError::BadRequest(format!(
                "the import preview failed and nothing was written. hledger said:\n{}",
                crate::error::tool_output_tail(&failed.failed.stderr)
            )));
        }
        WireDryRun::Proposed(proposal) => {
            // A statement balance that does not reconcile REFUSES the run, which
            // is stricter than the screen — there the number is shown in red and
            // the person decides. A script has no such person, and "imported
            // anyway, into books that no longer agree with the statement" is not
            // a thing to do quietly.
            if let Some(balance) = &proposal.balance
                && !balance.matches
            {
                return Err(AppError::BadRequest(format!(
                    "the statement balance {} does not match the journal's {}, so nothing was \
                     written. Difference: {}.",
                    balance.statement,
                    balance.computed,
                    balance.difference.as_deref().unwrap_or("not a number"),
                )));
            }
            let balance = proposal
                .balance
                .as_ref()
                .map(|balance| format!("{} matches the journal", balance.computed));
            (proposal.count, proposal.status, balance)
        }
    };

    if args.dry_run {
        return Ok(CliImportReport {
            command,
            status,
            count,
            balance,
            written: None,
        });
    }

    let journal_id = request.journal_id.clone();
    let commit = run_commit(
        state,
        &WireCommitRequest {
            plan: request,
            write_assertion: args.write_assertion,
            journal_edits: Vec::new(),
        },
    )?;

    // Only when it is both asked for and needed. `run_sort` is a no-op on a
    // journal already in order, but saying so costs a whole-file read. A sort
    // the `autoSortJournal` preference already made is reported as one.
    let auto = commit.ordering.sorted;
    let sorted = match (args.sort, commit.ordering.in_order) {
        (true, false) => Some(
            run_sort(
                state,
                &WireSortRequest {
                    journal_id: journal_id.clone(),
                },
            )?
            .moved,
        ),
        (true, true) => Some(auto),
        (false, _) => (auto > 0).then_some(auto),
    };

    Ok(CliImportReport {
        command,
        status,
        count,
        balance,
        written: Some(CliImportWritten {
            csv: commit.csv_written,
            journal: commit.journal_written,
            imported: commit.imported,
            in_order: commit.ordering.in_order || sorted.is_some(),
            sorted,
        }),
    })
}

/// "`--output` is required" / "`--output` and `--rules` are required" — the
/// grammar for [`cli_import_csv`]'s missing-flag refusal.
fn missing_sentence(missing: &[&str]) -> String {
    match missing {
        [one] => format!("{one} is"),
        many => format!("{} are", many.join(" and ")),
    }
}

/// The QuickBooks Journal branch of [`cli_import`].
///
/// No stage: unlike the GUI (`stage_upload` → `qb_journal_api::preview`/
/// `commit`, reading a parsed [`ledgeline_core::qb_journal::QbJournal`] back
/// out of [`crate::qb_journal_api::QbStageArea`] by `stageId`), this process
/// already has `bytes` in hand and parses them directly — a stage exists to
/// let a *later, separate* HTTP request find the same parse again, and there
/// is no later request here.
///
/// # No second write path
///
/// The unmapped-accounts check, the build, the classify, the
/// write, and the post-write ordering report are exactly
/// `qb_journal_api::commit_journal`'s body — the same function `commit`'s
/// HTTP handler now calls too (see that function's own docs). This function
/// is glue: turn `CliImport`'s flags into a refusal-or-report, and turn
/// `commit_journal`'s [`WireQbCommit`](crate::qb_journal_api::WireQbCommit)
/// into [`CliQbReport`].
///
/// # The dry run always happens
///
/// Mirrors [`cli_import_csv`]'s own rule (see `cli_import`'s docs) for the
/// same reason: `qb_journal_api::classify_report` always runs first (an alias
/// scan plus an in-memory classify — no subprocess, so unlike the CSV path's
/// real `hledger import --dry-run` cost, this buys the same "know before you
/// write" guarantee for nothing), and only when `--dry-run` was **not** given
/// does this go on to call `commit_journal`, which is the one function that
/// actually writes. See `classify_report`'s own doc comment for why this is a
/// second function rather than a `write: bool` parameter threaded through
/// `commit_journal`.
fn cli_import_qb_journal(
    state: &AppState,
    args: &CliImport,
    parsed: QbJournal,
    name: &str,
    journal_id: &str,
    root_id: &str,
) -> Result<CliQbReport, AppError> {
    // `-o`/`-r`/`--balance`/`--balance-account`/`--write-assertion` are
    // refused BY NAME, never silently ignored — there is no CSV or rules
    // file in this path, and no single statement balance to reconcile
    // against, since one export can write into several accounts across
    // several files in one run.
    let mut extra = Vec::new();
    if args.output.is_some() {
        extra.push("--output");
    }
    if args.rules.is_some() {
        extra.push("--rules");
    }
    if args.balance.is_some() {
        extra.push("--balance");
    }
    if args.balance_account.is_some() {
        extra.push("--balance-account");
    }
    if args.write_assertion {
        extra.push("--write-assertion");
    }
    if !extra.is_empty() {
        return Err(AppError::BadRequest(format!(
            "{} not used for a {}: there is no CSV or rules file in this path, and no single \
             statement balance to reconcile against, since one export can write into several \
             accounts across several files in one run.",
            missing_sentence(&extra),
            export_noun(parsed.source),
        )));
    }

    let requested = crate::qb_journal_api::parse_mode(args.names.as_deref())?;
    let list = args
        .account_list
        .as_deref()
        .map(cli_account_list)
        .transpose()?;
    let journal = Arc::clone(&state.snapshot().journal);
    let mode = crate::qb_journal_api::mode_for(&parsed, &journal, requested)?;
    let list_ref = list.as_ref().map(|(_, list)| list);
    let (batch, declaring) = cli_declare_batch(&journal, &parsed, mode, list_ref)?;

    let command = qb_cli_invocation(
        name,
        journal_id,
        (root_id != journal_id).then_some(root_id),
        QbCliFlags {
            sort: args.sort,
            dry_run: args.dry_run,
            update_changed: args.update_changed,
            names: mode.as_str(),
            account_list: list.as_ref().map(|(shown, _)| shown.as_str()),
        },
    );
    let account_list = list_ref.map(|list| {
        let matched = ledgeline_core::qb_accounts::list_match(&parsed, list);
        CliQbList {
            accounts: list.accounts.len(),
            unused: matched.unused.len(),
            missing: matched.missing,
        }
    });

    let report = crate::qb_journal_api::classify_report(state, &parsed, Some(mode), &declaring)?;
    let transaction_count = parsed.transactions.len();
    let posting_count = parsed
        .transactions
        .iter()
        .map(|txn| txn.postings.len())
        .sum();
    let date_format = parsed.date_format.format.clone();
    let date_format_ambiguous = parsed.date_format.ambiguous;

    if args.dry_run {
        return Ok(CliQbReport {
            command,
            transaction_count,
            posting_count,
            date_format,
            date_format_ambiguous,
            new: report.new,
            unchanged: report.unchanged,
            conflicting: report.conflicting,
            conflicts: report.conflicts,
            update_changed: args.update_changed,
            updatable: report.updatable,
            names: mode.as_str(),
            account_list,
            declared: batch.declare.iter().map(|decl| decl.name.clone()).collect(),
            tagged: batch
                .add_tags
                .iter()
                .map(|(name, _)| name.clone())
                .collect(),
            left_alone: batch
                .skipped
                .iter()
                .map(|skip| (skip.account.clone(), skip.reason.clone()))
                .collect(),
            written: None,
        });
    }

    let declared = crate::qb_accounts_api::write_batch(state, batch)?;
    let commit = crate::qb_journal_api::commit_journal(
        state,
        &parsed,
        Some(mode),
        args.update_changed,
        &crate::qb_journal_api::QbReview::default(),
    )?;
    let journals: Vec<String> = commit
        .ordering
        .files
        .iter()
        .map(|file| file.journal_id.clone())
        .collect();

    // Only when it is both asked for and needed, exactly the CSV path's own
    // rule — but per FILE, since a multi-year import can touch more than
    // one (`qb_journal_api`'s own module docs).
    // A sort the `autoSortJournal` preference already made is reported as one.
    let auto = commit.ordering.sorted;
    let sorted = if args.sort {
        let mut moved = auto;
        for file in &commit.ordering.files {
            if file.in_order {
                continue;
            }
            moved += run_sort(
                state,
                &WireSortRequest {
                    journal_id: file.journal_id.clone(),
                },
            )?
            .moved;
        }
        Some(moved)
    } else {
        (auto > 0).then_some(auto)
    };

    Ok(CliQbReport {
        command,
        transaction_count,
        posting_count,
        date_format,
        date_format_ambiguous,
        new: report.new,
        unchanged: report.unchanged,
        conflicting: report.conflicting,
        conflicts: report.conflicts,
        update_changed: args.update_changed,
        updatable: report.updatable,
        names: mode.as_str(),
        account_list,
        declared: declared.declared,
        tagged: declared.tagged,
        left_alone: declared
            .skipped
            .into_iter()
            .map(|skip| (skip.account, skip.reason))
            .collect(),
        written: Some(CliQbWritten {
            journals,
            imported: commit.imported,
            updated: commit.updated,
            in_order: commit.ordering.in_order || sorted.is_some(),
            sorted,
        }),
    })
}

/// The switches [`qb_cli_invocation`] echoes.
struct QbCliFlags<'a> {
    sort: bool,
    dry_run: bool,
    update_changed: bool,
    names: &'static str,
    account_list: Option<&'a str>,
}

/// Read `--account-list`: the path as given (for the echoed command line)
/// and the list, read exactly as the screen's upload is, under the same cap.
fn cli_account_list(
    path: &Path,
) -> Result<(String, ledgeline_core::qb_accounts::AccountList), AppError> {
    let name = cli_upload_name(path)?;
    let unreadable = |error: std::io::Error| {
        AppError::BadRequest(format!(
            "{} could not be read: {}",
            quoted(&path.display().to_string()),
            error.kind()
        ))
    };
    let cap = u64::try_from(stage::MAX_UPLOAD_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(unreadable)?
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() > stage::MAX_UPLOAD_BYTES {
        return Err(AppError::BadRequest(format!(
            "the Account List is larger than the {} MiB import limit",
            stage::MAX_UPLOAD_BYTES / (1024 * 1024)
        )));
    }
    let list = crate::qb_accounts_api::read_list(&name, &bytes)?;
    Ok((path.display().to_string(), list))
}

/// The declarations a command-line run writes before its transactions, and
/// (keep mode) the export accounts they cover.
///
/// Keep mode has nobody to confirm a type, so it declares only accounts the
/// Account List types (or whose type their declared or listed children
/// settle), and refuses the run, naming the rest, when any is left over.
/// Rename mode declares the new accounts aliases map to, from the list.
fn cli_declare_batch(
    journal: &ledgeline_core::model::Journal,
    parsed: &QbJournal,
    mode: ledgeline_core::qb_accounts::NameMode,
    list: Option<&ledgeline_core::qb_accounts::AccountList>,
) -> Result<(crate::qb_accounts_api::DeclareBatch, Vec<String>), AppError> {
    use ledgeline_core::qb_accounts::{self as qba, NameMode, TypeSource};
    match mode {
        NameMode::Keep => {
            let plan = qba::keep_plan(parsed, journal, list);
            let (settled, open): (Vec<_>, Vec<_>) = plan.pending.iter().partition(|account| {
                matches!(
                    account.suggested,
                    Some((_, TypeSource::List | TypeSource::Children))
                )
            });
            if !open.is_empty() {
                return Err(AppError::BadRequest(format!(
                    "these QuickBooks accounts need a type, and no Account List gives one, so \
                     nothing was written: {}. Give --account-list with QuickBooks' Account List, \
                     declare them in the journal yourself, or use --names rename.",
                    open.iter()
                        .map(|account| match account.suggested {
                            Some((kind, _)) =>
                                format!("{} (perhaps {})", account.name, qba::type_letter(kind)),
                            None => account.name.clone(),
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            let chosen: Vec<(String, ledgeline_core::reports::AccountType)> = settled
                .iter()
                .filter_map(|account| {
                    account
                        .suggested
                        .map(|(kind, _)| (account.source.clone(), kind))
                })
                .collect();
            let declaring = chosen.iter().map(|(source, _)| source.clone()).collect();
            let batch = crate::qb_accounts_api::keep_batch(journal, parsed, list, &chosen)?;
            Ok((batch, declaring))
        }
        NameMode::Rename => {
            let batch = match list {
                Some(list) => crate::qb_accounts_api::rename_batch(
                    journal,
                    parsed,
                    list,
                    &qba::export_accounts(parsed),
                ),
                None => crate::qb_accounts_api::DeclareBatch::default(),
            };
            Ok((batch, Vec::new()))
        }
    }
}

/// The `ledgeline import …` line for a QuickBooks Journal run — the
/// QuickBooks-Journal analogue of [`cli_invocation`]. Not that function
/// reused: this format has no rules file, CSV destination, or balance to
/// name (see [`CliQbReport::command`]'s own docs), so [`CliRun`]'s
/// [`WireDryRunRequest`]-shaped `plan` field has nothing to hold here.
fn qb_cli_invocation(
    input: &str,
    journal_id: &str,
    root_journal: Option<&str>,
    flags: QbCliFlags<'_>,
) -> String {
    let QbCliFlags {
        sort,
        dry_run,
        update_changed,
        names,
        account_list,
    } = flags;
    let mut argv: Vec<String> = ["ledgeline", "import", "-i", input, "-j", journal_id]
        .into_iter()
        .map(str::to_string)
        .collect();
    if let Some(root) = root_journal {
        argv.push("--root-journal".to_string());
        argv.push(root.to_string());
    }
    if sort {
        argv.push("--sort".to_string());
    }
    if dry_run {
        argv.push("--dry-run".to_string());
    }
    if update_changed {
        argv.push("--update-changed".to_string());
    }
    // The mode the run resolved to, always: the journal's default can change
    // once the import has written, and the line must reproduce this run.
    argv.push("--names".to_string());
    argv.push(names.to_string());
    if let Some(list) = account_list {
        argv.push("--account-list".to_string());
        argv.push(list.to_string());
    }
    argv.iter()
        .map(|argument| shell_quote(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The `--input` file's own name, validated exactly as an upload's
/// `X-Ledgeline-Filename` is.
///
/// The same check rather than a laxer one because the name does the same two
/// jobs here that it does there — it decides the format and it is echoed back —
/// and because a CLI is not a reason to relax a rule the HTTP surface keeps.
fn cli_upload_name(input: &Path) -> Result<String, AppError> {
    let malformed = || {
        AppError::BadRequest(format!(
            "{} does not end in a usable file name",
            quoted(&input.display().to_string())
        ))
    };
    let name = input
        .file_name()
        .ok_or_else(malformed)?
        .to_str()
        .ok_or_else(malformed)?;
    let well_formed = !name.is_empty()
        && name.len() <= MAX_FILENAME_BYTES
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !ledgeline_core::text::has_ascii_control(name);
    well_formed.then(|| name.to_string()).ok_or_else(malformed)
}

/// Which journal handle `path` names, by matching it against the same target
/// list [`resolve_journal`] resolves against.
///
/// Deliberately a search of [`journals::targets`] rather than
/// `path.strip_prefix(root)`: the handles are the engine's, derived from the
/// files this parse actually read, so a path that is not one of them is not a
/// file this journal includes — and saying which ones it *does* include is the
/// useful half of that refusal.
fn cli_journal_id(
    state: &AppState,
    location: &JournalLocation,
    path: &Path,
) -> Result<String, AppError> {
    let wanted = std::fs::canonicalize(path).map_err(|error| {
        AppError::BadRequest(format!(
            "{} could not be resolved: {}",
            quoted(&path.display().to_string()),
            error.kind()
        ))
    })?;
    // The argument is a path the user typed, so it is resolved on disk; what it
    // is compared against is the journal's own handles, placed in its vault.
    let wanted = location.path_of(&wanted);
    let targets = targets_of(&state.snapshot());
    let root = location.root_dir();
    targets
        .iter()
        .find(|target| wanted.is_some() && root.join(&target.id).ok() == wanted)
        .map(|target| target.id.clone())
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not part of this journal. It includes: {}",
                quoted(&path.display().to_string()),
                targets
                    .iter()
                    .map(|target| target.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })
}

/// Which rules-file handle `path` names, by matching it against the discovery
/// scan — the only id → rules-file resolution this codebase has.
fn cli_rules_id(
    discovery: &Discovery,
    location: &JournalLocation,
    path: &Path,
) -> Result<String, AppError> {
    let wanted = std::fs::canonicalize(path).map_err(|error| {
        AppError::BadRequest(format!(
            "{} could not be resolved: {}",
            quoted(&path.display().to_string()),
            error.kind()
        ))
    })?;
    let wanted = location.path_of(&wanted);
    discovery
        .files
        .iter()
        .find(|found| {
            wanted.is_some()
                && discovery
                    .resolve(&found.id)
                    .is_some_and(|found| Some(found.path().vault_path()) == wanted.as_ref())
        })
        .map(|found| found.id.clone())
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} is not a rules file beside this journal. Found: {}",
                quoted(&path.display().to_string()),
                if discovery.files.is_empty() {
                    "none".to_string()
                } else {
                    discovery
                        .files
                        .iter()
                        .map(|found| found.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ))
        })
}

/// The `csvPath` handle for `path`: its location relative to the journal's own
/// directory, with `/` separators.
///
/// The one handle naming a file that need not exist, so — exactly as
/// [`resolve_destination`] does for the same reason — the **parent** is
/// canonicalized and required to be inside the root, and the file name is joined
/// on afterwards. `resolve_destination` then re-checks all of it when the plan
/// resolves; this only has to produce a handle, not to trust one.
fn cli_csv_path(location: &JournalLocation, path: &Path) -> Result<String, AppError> {
    let outside = || {
        AppError::BadRequest(format!(
            "{} is not inside this journal's own directory, so an import cannot write there",
            quoted(&path.display().to_string())
        ))
    };
    let (parent, name) = path
        .parent()
        .zip(path.file_name().and_then(|name| name.to_str()))
        .ok_or_else(outside)?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    // The user typed a path, so its parent is resolved on disk, then placed in
    // the journal's vault and held to the include root there.
    let parent = std::fs::canonicalize(parent).map_err(|_| outside())?;
    let parent = location.path_of(&parent).ok_or_else(outside)?;
    let root = location.root_dir();
    if !parent.starts_with(&root) {
        return Err(outside());
    }
    let mut components: Vec<&str> = parent.segments().skip(root.segments().count()).collect();
    components.push(name);
    Ok(components.join("/"))
}

/// `POST /api/import/hledger-conf` — install the journal's aliases into an
/// `hledger.conf` beside it, so a terminal `hledger import` maps the same
/// accounts this screen does.
///
/// A **new write target**, and so it gets the same discipline as every other one
/// in this crate rather than a lighter one because the file is small:
///
/// 1. **Editing must be enabled**, exactly as for a journal or a rules file.
/// 2. **The location is fixed** — `hledger.conf` in the journal's own directory.
///    No component comes from the client, so there is no handle to validate and
///    no path arithmetic to get wrong; `$HOME` and the XDG config dir are never
///    written. See [`resolve_conf`].
/// 3. **Confinement, file type, symlinks** — [`parse::confine`], then
///    `symlink_metadata`: absent or a regular file. See [`resolve_conf`].
/// 4. **Content provenance** — the request carries a revision and nothing else.
///    Every byte written is either a byte read from that file moments ago or
///    [`hledger_conf`]'s own rendering of an `alias` directive the journal
///    already declares.
/// 5. **Revision / 409** — the same model as the rules and alias editors, with
///    the empty string as the revision of a file that does not exist, re-checked
///    immediately before the write.
pub(crate) async fn write_hledger_conf(
    State(state): State<AppState>,
    payload: Result<Json<WireConfRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(crate::error::editing_disabled());
    }
    // The same mutex the import and alias writes take. A config file is read by
    // every hledger invocation an import makes, so rewriting one while an import
    // is in flight would change that import's rules underneath it.
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || run_write_conf(&state, &request)).await?;
    Ok(no_store(body))
}

/// The whole of the config write, synchronously. Every `?` is a decision to
/// write nothing.
fn run_write_conf(
    state: &AppState,
    request: &WireConfRequest,
) -> Result<WireConfWritten, AppError> {
    let location = books(state, "journal", hledger_conf::CONF_NAME)?;
    let target = resolve_conf(&location);
    if !target.writable {
        return Err(AppError::BadRequest(format!(
            "{} cannot be written: a config file must be a readable regular file in your \
             journal's own directory, not a symlink or a directory, and no larger than {} KiB",
            quoted(&target.id),
            hledger_conf::MAX_CONF_BYTES / 1024
        )));
    }
    if target.revision != request.revision {
        return Err(AppError::Conflict(format!(
            "{} changed on disk since this page read it, so nothing was written. Reload and try \
             again.",
            quoted(&target.id)
        )));
    }

    // Layer 4: recomputed here, never taken from the request.
    let declared = aliases::forward(&state.snapshot().journal);
    let (additions, _) = target.missing(&declared);
    if additions.is_empty() {
        // Nothing to add writes NOTHING — not even byte-identical content, which
        // would still bump mtime and wake somebody's watch loop. The same lesson
        // `rules_api` and `alias_api` both record.
        return Ok(WireConfWritten {
            conf_path: target.id,
            created: false,
            added: Vec::new(),
            revision: target.revision,
        });
    }

    let base = if target.exists {
        target.text.clone()
    } else {
        hledger_conf::new_file_header()
    };
    let new_text = hledger_conf::with_aliases(&base, &additions);

    // Pinned. An existing file is replaced only if it is still the inode and
    // bytes read above (`Vault::replace`, checked through the descriptor being
    // replaced right up to the rename on the desktop); a new one is created
    // exclusively (`Vault::create_new`, `O_EXCL | O_NOFOLLOW` on disk), so a
    // file or a link planted since the read is refused rather than written
    // through.
    let vault = location.vault();
    let written = match (&target.read, target.exists) {
        (Some(read), true) => vault
            .replace(&target.path, new_text.as_bytes(), read)
            .map(|_| ()),
        (_, true) => Err(VaultError::Changed {
            path: target.path.to_string(),
        }),
        (_, false) => vault
            .create_new(&target.path, new_text.as_bytes())
            .map(|_| ())
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    VaultError::Changed {
                        path: target.path.to_string(),
                    }
                } else {
                    error
                }
            }),
    };
    written.map_err(|error| match error {
        VaultError::Changed { .. } => AppError::Conflict(format!(
            "{} changed on disk since this page read it, so nothing was written. Reload and try \
             again.",
            quoted(&target.id)
        )),
        // Only the `ErrorKind`: a write error can carry the temp path.
        other => AppError::Internal(format!(
            "{} could not be written: {}. Nothing else was changed.",
            quoted(&target.id),
            other.kind()
        )),
    })?;

    Ok(WireConfWritten {
        conf_path: target.id,
        created: !target.exists,
        added: additions,
        // From what we WROTE, never from a re-read: a re-read could pick up
        // somebody else's write and hand this client a token for bytes it has
        // never seen, which is how the next write clobbers that person silently.
        revision: Fingerprint::of_bytes(new_text.as_bytes()).token(),
    })
}

/// `GET /api/prefs` — the stored preferences.
pub(crate) async fn prefs_get(State(state): State<AppState>) -> Result<Response, AppError> {
    let Json(body) = compute(move || Ok(WirePrefs::from(&prefs::load(state.app_dirs())))).await?;
    Ok(no_store(body))
}

/// `PUT /api/prefs` — replace them.
///
/// `hledgerPath` is validated by the store and a bad value is rejected with a
/// `400` rather than persisted: a path that fails at *import* time, several
/// screens later, as "could not run hledger" is the mysterious-failure shape the
/// preferences module exists to prevent.
pub(crate) async fn prefs_put(
    State(state): State<AppState>,
    payload: Result<Json<WirePrefs>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let Json(body) = compute(move || {
        let prefs = Prefs {
            hledger_path: request.hledger_path.as_deref().map(PathBuf::from),
        };
        prefs::store(state.app_dirs(), &prefs)
            .map_err(|error| AppError::BadRequest(error.to_string()))?;
        Ok(WirePrefs::from(&prefs))
    })
    .await?;
    Ok(no_store(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The syntactic gate in full. Every rejected shape is one that must never
    /// reach the filesystem; every accepted one is something a scan or a
    /// projection could genuinely have produced.
    #[test]
    fn a_relative_handle_is_accepted_only_in_the_shape_a_scan_produces() {
        for id in [
            "bank.csv",
            "import/2026/bank.csv",
            "a/b/c/d/e/f/g/h/deep.csv",
            "Bank.CSV",
            "kaffee-über.csv",
        ] {
            assert!(
                validate_relative_id(id, "CSV destination", Some(".csv")).is_ok(),
                "{id} should be accepted"
            );
        }

        for id in [
            "",
            "../escape.csv",
            "a/../b.csv",
            "./a.csv",
            "/etc/passwd.csv",
            "a\\b.csv",
            "C:/x.csv",
            "a.csv:stream",
            "x.txt",
            ".csv",
            "a//b.csv",
            "a/b/c/d/e/f/g/h/i/j.csv",
            "a\u{0}.csv",
            "a\n.csv",
        ] {
            assert!(
                validate_relative_id(id, "CSV destination", Some(".csv")).is_err(),
                "{id:?} should be rejected"
            );
        }

        // A journal handle has no required suffix — real journals are `.journal`,
        // `.hledger`, `.ledger` and `.j` — but every other rule still applies.
        assert!(validate_relative_id("2026/2026.hledger", "journal id", None).is_ok());
        assert!(validate_relative_id("../secrets.journal", "journal id", None).is_err());
    }

    /// The upload header is REFUSED rather than stripped. Silently turning
    /// `../../.bashrc` into `.bashrc` hides both the attack and the bug.
    #[test]
    fn a_path_shaped_filename_header_is_refused() {
        let header = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(
                HeaderName::from_static(FILENAME_HEADER),
                axum::http::HeaderValue::from_str(value).expect("test header"),
            );
            headers
        };
        assert_eq!(
            bare_filename(&header("bank.csv")).as_deref(),
            Ok("bank.csv")
        );
        assert_eq!(
            bare_filename(&header("  bank.csv  ")).as_deref(),
            Ok("bank.csv")
        );
        for bad in [
            "../../.bashrc",
            "/etc/passwd",
            "sub/bank.csv",
            "a\\b.csv",
            "C:bank.csv",
            "..",
            ".",
            "",
            "   ",
        ] {
            assert!(
                bare_filename(&header(bad)).is_err(),
                "{bad:?} must be refused"
            );
        }
        // No header at all is its own refusal, not a default.
        assert!(bare_filename(&HeaderMap::new()).is_err());
    }

    /// The count comes from OUR parse of hledger's stdout, and only falls back
    /// to its prose when that fails.
    #[test]
    fn the_transaction_count_is_parsed_not_scraped() {
        let entries = "2026-02-01 GROCERY\n    expenses:food  $1.00\n    assets:cash  $-1.00\n\n\
                       2026-02-02 FUEL\n    expenses:car  $2.00\n    assets:cash  $-2.00\n";
        assert_eq!(count_transactions(entries), Some(2));
        assert_eq!(count_transactions("this is not a journal at all @@@"), None);

        assert_eq!(
            reported_count(
                "would import 3 new transactions from bank.csv:\n",
                "would import"
            ),
            Some(3)
        );
        assert_eq!(
            reported_count(
                "imported 12 new transactions from bank.csv to x\n",
                "imported"
            ),
            Some(12)
        );
        assert_eq!(reported_count("nothing to say\n", "would import"), None);
    }

    /// The balance reader takes machine output only, and says "I do not know"
    /// rather than guessing at a shape it was not given.
    #[test]
    fn the_balance_is_read_from_csv_output() {
        let csv = "\"account\",\"balance\"\n\"assets:bank:checking\",\"$2945.05\"\n";
        assert_eq!(balance_from_csv(csv).as_deref(), Some("$2945.05"));
        // A query that matched nothing is a real answer, not a zero.
        assert_eq!(balance_from_csv("\"account\",\"balance\"\n"), None);
        assert_eq!(balance_from_csv(""), None);
    }

    /// Exact-decimal reconciliation, including the shapes a bank actually
    /// produces and the ones this parser must decline.
    #[test]
    fn money_round_trips_through_the_exact_decimal() {
        let parse_money = |text: &str| split_amount(text).and_then(|amount| amount.value());
        let render = |value: Dec| render_money_at(value, value.places);
        for (text, rendered) in [
            ("$2945.05", "2945.05"),
            ("2945.05", "2945.05"),
            ("$2,945.05", "2945.05"),
            ("-3238.65", "-3238.65"),
            ("2945.05 USD", "2945.05"),
            ("0", "0"),
        ] {
            let parsed = parse_money(text).unwrap_or_else(|| panic!("{text} should parse"));
            assert_eq!(render(parsed), rendered, "{text}");
        }
        assert_eq!(render(parse_money("$-5.00").expect("signed")), "-5.00");

        // A MULTI-COMMODITY balance is not a number we may subtract, and saying
        // so beats reporting a plausible wrong one. This is the case that has
        // already been got wrong once: stripping `,` as a thousands separator
        // first turns `$10.00, 3 AAPL` into `10.003`.
        for ambiguous in [
            "$10.00, 3 AAPL",
            "3 AAPL, $10.00",
            "$10.00 3 AAPL",
            "1.234.567,89",
            "",
            "$",
            "USD",
        ] {
            assert!(
                parse_money(ambiguous).is_none(),
                "{ambiguous:?} must not be read as one amount"
            );
        }
    }

    /// **Rendering money is total: neither the requested scale nor the value's
    /// own can turn a short input into an unbounded allocation.**
    ///
    /// Built with [`Dec::new`] rather than by parsing, deliberately. `Dec::parse`
    /// caps scale at `MAX_PARSE_PLACES`, so an end-to-end test through
    /// [`reconcile`] would pass whether or not this function clamps anything —
    /// it would be testing the parser. The property here is that
    /// [`render_money_at`] is bounded *on its own terms*, because it is a
    /// renderer and renderers do not get to assume their caller validated
    /// something.
    ///
    /// The sibling defect: an unclamped `places` feeding `"0".repeat(…)` in
    /// `convert::ofx` turned a 345-byte statement into a 20 MB render. This one
    /// had two such repeats — one for the requested scale, one for the value's.
    #[test]
    fn rendering_money_is_bounded_whatever_scale_it_is_handed() {
        // The bound, in bytes: a sign, an integer part, a point, and at most
        // `MAX_RENDER_PLACES` fractional digits. `i128` tops out at 39 digits.
        let ceiling = usize::try_from(MAX_RENDER_PLACES).expect("fits") + 64;

        // 1. An absurd scale on the VALUE — the second `repeat`.
        let deep = Dec::new(12345, u32::MAX);
        assert!(
            render_money_at(deep, 2).len() <= ceiling,
            "a value scale of u32::MAX must not allocate proportionally"
        );

        // 2. An absurd REQUESTED scale — the first `repeat`, which pads the
        //    mantissa out to the width asked for.
        let ordinary = Dec::new(294_505, 2);
        assert!(
            render_money_at(ordinary, u32::MAX).len() <= ceiling,
            "a requested scale of u32::MAX must not allocate proportionally"
        );

        // 3. Both at once.
        assert!(render_money_at(deep, u32::MAX).len() <= ceiling);

        // And the clamp is inert for every scale a real balance carries: below
        // the bound the function still refuses to truncate, which is the
        // property the reconciliation depends on.
        assert_eq!(render_money_at(ordinary, 0), "2945.05", "no truncation");
        assert_eq!(render_money_at(ordinary, 4), "2945.0500", "pads instead");
        assert_eq!(render_money_at(Dec::new(-500, 2), 2), "-5.00");
        assert_eq!(render_money_at(Dec::zero(), 2), "0.00");
    }

    /// The reconciliation's three fields have to agree with each other: a zero
    /// difference is exactly a match.
    #[test]
    fn a_reconciliation_matches_only_when_the_difference_is_zero() {
        let matched = reconcile("2945.05", Some("$2945.05".to_string()));
        assert!(matched.matches);
        assert_eq!(matched.difference.as_deref(), Some("$0.00"));

        let off = reconcile("2945.05", Some("$1950.05".to_string()));
        assert!(!off.matches);
        assert_eq!(off.difference.as_deref(), Some("$995.00"));

        // An unreadable computed balance reports no difference rather than a
        // wrong one, and never claims a match.
        let unknown = reconcile("2945.05", Some("$10.00, 3 AAPL".to_string()));
        assert!(!unknown.matches);
        assert_eq!(unknown.difference, None);
        assert_eq!(unknown.statement, "2945.05", "both sides stay verbatim");
        assert_eq!(unknown.computed, "$10.00, 3 AAPL");

        // A balance hledger could not compute AT ALL is an absence, not a zero:
        // `computed: "0"` here would claim the account is empty and hand the
        // user the whole statement amount as the difference.
        let uncomputed = reconcile("2945.05", None);
        assert!(!uncomputed.matches);
        assert_eq!(uncomputed.computed, "");
        assert_eq!(uncomputed.difference, None);
    }

    /// **Both sides of a reconciliation are comparable.** The user types a bare
    /// number into a form whose placeholder is `2945.05`; hledger answers
    /// `$2945.05`. Rendering those two beside each other unchanged is a screen
    /// that says "match" above two strings that visibly differ.
    #[test]
    fn a_reconciliation_puts_both_sides_in_one_representation() {
        let matched = reconcile("2945.05", Some("$2945.05".to_string()));
        assert_eq!(matched.statement, "$2945.05");
        assert_eq!(matched.computed, "$2945.05");
        assert!(matched.matches);

        // Scale is shared too: `2945.8` typed against `$2945.80` computed is one
        // number, and must not read as two.
        let scaled = reconcile("2945.8", Some("$2945.80".to_string()));
        assert_eq!(scaled.statement, "$2945.80");
        assert_eq!(scaled.computed, "$2945.80");
        assert!(scaled.matches);

        // A trailing commodity is carried on the same side hledger put it.
        let suffixed = reconcile("2945.05", Some("2945.05 USD".to_string()));
        assert_eq!(suffixed.statement, "2945.05 USD");
        assert_eq!(suffixed.difference.as_deref(), Some("0.00 USD"));

        // Digit grouping is normalised away, so `$2,945.05` and `2945.05` do not
        // read as different numbers either.
        let grouped = reconcile("2,945.05", Some("$2945.05".to_string()));
        assert_eq!(grouped.statement, "$2945.05");
        assert!(grouped.matches);

        // A journal that genuinely has no commodity keeps a bare pair; nothing
        // is invented to make them look richer than they are.
        let bare = reconcile("2945.05", Some("2945.05".to_string()));
        assert_eq!(bare.statement, "2945.05");
        assert_eq!(bare.computed, "2945.05");

        // A negative statement keeps its sign inside the commodity, the way
        // hledger writes one.
        let negative = reconcile("-3238.65", Some("$-3238.65".to_string()));
        assert_eq!(negative.statement, "$-3238.65");
        assert!(negative.matches);
    }

    /// A money string splits into a commodity and a numeral, and the commodity
    /// survives — which is the whole of the assertion fix.
    #[test]
    fn an_amount_keeps_the_commodity_around_it() {
        let dollars = split_amount("$2,945.05").expect("a prefixed amount");
        assert!(dollars.has_commodity());
        assert_eq!(dollars.wrap("0"), "$0");
        assert_eq!(dollars.prefix, "$");

        let suffixed = split_amount("2945.05 USD").expect("a suffixed amount");
        assert!(suffixed.has_commodity());
        assert_eq!(suffixed.wrap("0"), "0 USD");

        // The sign is not part of the commodity, on either spelling.
        for signed in ["$-5.00", "-$5.00"] {
            let amount = split_amount(signed).expect(signed);
            assert_eq!(amount.prefix, "$", "{signed}");
            assert!(amount.negative, "{signed}");
            assert_eq!(amount.wrap("0"), "$0", "{signed}");
        }

        // A BARE amount is the trap, and it has to be visible as one rather than
        // read as "dollars, presumably".
        let bare = split_amount("2945.05").expect("a bare amount");
        assert!(!bare.has_commodity());
        assert_eq!(bare.wrap("0"), "0");
    }

    /// **The regression for fact 4 in our own output.** A statement balance with
    /// no currency symbol must not be written as a bare assertion: that asserts a
    /// balance in the empty commodity, which hledger computes as 0, and the
    /// assertion fails on every check from then on.
    #[test]
    fn an_assertion_carries_the_commodity_of_the_computed_balance() {
        let bare = split_amount("2949.80").expect("the user's number");
        let computed = split_amount("$2949.80").expect("hledger's answer");

        let written = assertion_lines("2026-01-20", "assets:bank:checking", &bare, Some(&computed))
            .expect("a commodity was available");
        assert!(
            written.contains("assets:bank:checking    $0 = $2949.80"),
            "the assertion must carry the commodity on BOTH amounts: {written}"
        );
        assert!(
            written.starts_with("2026-01-20 assert balances  ; assert:\n"),
            "the `hledger close --assert` shape: {written}"
        );

        // What the user typed WINS: they were explicit, and hledger's own check
        // is what tells them if they were wrong.
        let typed = split_amount("€2949.80").expect("an explicit commodity");
        let explicit = assertion_lines("2026-01-20", "assets:bank", &typed, Some(&computed))
            .expect("the user's own commodity");
        assert!(explicit.contains("€0 = €2949.80"), "{explicit}");

        // A journal that genuinely carries no commodity gets a bare assertion,
        // which is correct there and is not the same as not knowing.
        let bare_journal = split_amount("2949.80").expect("a bare computed balance");
        let plain = assertion_lines("2026-01-20", "assets:bank", &bare, Some(&bare_journal))
            .expect("a bare journal is an answer");
        assert!(plain.contains("assets:bank    0 = 2949.80"), "{plain}");

        // And with NOTHING to take a commodity from, the assertion is REFUSED.
        // A silently-wrong assertion is worse than none: it is a line the user
        // did not write that fails every later `hledger check`.
        let refused = assertion_lines("2026-01-20", "assets:bank", &bare, None);
        assert!(refused.is_err(), "a bare assertion must never be written");
        assert!(
            refused.unwrap_err().to_string().contains("currency"),
            "the refusal must say what is missing"
        );
    }

    /// The destination default follows the rules file the user picked, which is
    /// both the file that rules file describes and a directory they already keep
    /// statements in.
    #[test]
    fn the_csv_default_follows_the_chosen_rules_file() {
        assert_eq!(
            default_csv_path("statement.ofx", Some("import/2026/bank.csv.rules")),
            "import/2026/bank.csv"
        );
        // A rules file not named after a CSV falls back to the upload's own name
        // in that rules file's directory.
        assert_eq!(
            default_csv_path("statement.ofx", Some("import/2026/bank.rules")),
            "import/2026/statement.csv"
        );
        assert_eq!(default_csv_path("statement.ofx", None), "statement.csv");

        // Whatever it derives must be something `resolve_destination` will then
        // accept, or the form starts out un-submittable.
        for (upload, rules) in [
            ("statement.ofx", Some("import/2026/bank.csv.rules")),
            ("statement.ofx", None),
            ("bank.csv", None),
        ] {
            let derived = default_csv_path(upload, rules);
            assert!(
                validate_relative_id(&derived, "CSV destination", Some(".csv")).is_ok(),
                "the default {derived:?} must itself be a valid destination"
            );
        }
    }

    /// A NEW CSV must have a name Windows can hold; an existing one keeps the
    /// name it has, so a Mac folder already holding `bank?.csv` still imports.
    #[test]
    fn a_new_csv_destination_must_be_portable() {
        let vault = ledgeline_core::vault::MemVault::new()
            .with_file("main.journal", "")
            .with_dir("import");
        let vault = if cfg!(windows) {
            vault
        } else {
            vault.with_file("import/bank?.csv", "")
        };
        let location = JournalLocation::new(
            std::sync::Arc::new(vault),
            VaultPath::new("main.journal").unwrap(),
        );
        assert!(resolve_destination(&location, "import/bank.csv").is_ok());
        for refused in ["import/bank?.csv", "import/CON.csv", "import/a|b.csv"] {
            if !cfg!(windows) && refused == "import/bank?.csv" {
                assert!(
                    resolve_destination(&location, refused).is_ok(),
                    "exists already"
                );
                continue;
            }
            let Err(AppError::BadRequest(message)) = resolve_destination(&location, refused) else {
                panic!("{refused:?} should be refused");
            };
            assert!(
                message.contains("cannot be used as a file or folder name"),
                "{message}"
            );
        }
    }

    /// The concatenation is ONE journal with ONE `-f`, and the journal is
    /// reached by an absolute `include` so its own relative includes still
    /// resolve. See [`verify_balance`] for why.
    #[test]
    fn the_concatenation_is_one_journal_reached_absolutely() {
        let text = concatenated(Path::new("/books/main.journal"), "2026-02-01 X\n");
        assert!(
            text.starts_with("include /books/main.journal\n"),
            "the journal must be included by absolute path: {text:?}"
        );
        assert!(text.contains("2026-02-01 X"));
    }

    /// **The bytes Ledgeline appends are the bytes hledger would have.**
    ///
    /// Pinned against a real `hledger import` run: a dry-run's stdout ends in a
    /// blank line, and the append is a leading newline plus that text with the
    /// blank line removed. Getting this wrong would show up as a creeping blank
    /// line at the end of a journal, once per import, forever.
    #[test]
    fn the_appended_bytes_match_hledgers_own_append() {
        // Verbatim from `hledger 1.52 import --dry-run` — note the trailing
        // blank line, which is hledger's, not a typo here.
        let stdout = "2026-02-01 GROCERY STORE\n    assets:bank:checking   $-405\n\
                      \x20   expenses:unknown        $405\n\n";
        assert_eq!(
            appended_text(stdout),
            "\n2026-02-01 GROCERY STORE\n    assets:bank:checking   $-405\n\
             \x20   expenses:unknown        $405\n",
        );

        // Exactly one trailing newline, however many the text arrived with.
        assert_eq!(appended_text("2026-02-01 A\n"), "\n2026-02-01 A\n");
        assert_eq!(appended_text("2026-02-01 A\n\n\n"), "\n2026-02-01 A\n");

        // Nothing proposed appends NOTHING — the same thing hledger does with a
        // statement holding no new rows.
        assert_eq!(appended_text(""), "");
        assert_eq!(appended_text("\n\n  \n"), "");
    }

    /// A CRLF journal gains CRLF lines and an LF journal LF lines, whatever
    /// hledger's own line endings were (hledger.exe writes CRLF; `Output`
    /// normalises it to LF before any of this sees it).
    #[test]
    fn the_append_takes_the_journals_own_line_endings() {
        let hledger_stdout = "2026-02-01 A\r\n    assets:bank  $-5\r\n    expenses\r\n\r\n";
        let normalised = hledger_stdout.replace("\r\n", "\n");
        let appended = appended_text(&normalised);

        let crlf_journal = b"2026-01-01 Opening\r\n    assets:bank  $10\r\n    equity\r\n";
        let landed = in_journal_terminator(crlf_journal, &appended);
        assert_eq!(
            landed,
            "\r\n2026-02-01 A\r\n    assets:bank  $-5\r\n    expenses\r\n"
        );
        let whole = [crlf_journal.as_slice(), landed.as_bytes()].concat();
        let whole = String::from_utf8(whole).unwrap();
        assert_eq!(
            whole.matches('\n').count(),
            whole.matches("\r\n").count(),
            "no bare LF in a CRLF journal: {whole:?}"
        );

        let lf_journal = b"2026-01-01 Opening\n    assets:bank  $10\n    equity\n";
        assert_eq!(in_journal_terminator(lf_journal, &appended), appended);
        // An empty journal has no terminator of its own: LF.
        assert_eq!(in_journal_terminator(b"", &appended), appended);
    }

    /// The count comes from the text that is actually appended, so it can never
    /// disagree with what landed.
    #[test]
    fn the_imported_count_is_the_entries_that_were_appended() {
        let entries = "2026-01-01 A\n    a  $1.00\n    b  $-1.00\n\n\
                       2026-02-01 B\n    a  $2.00\n    b  $-2.00\n\n";
        assert_eq!(count_transactions(entries), Some(2));
        assert_eq!(count_transactions(""), Some(0));
    }

    /// A hostile handle must not be able to put a control character, or a
    /// megabyte of text, into a user-facing error body.
    #[test]
    fn quoted_escapes_control_characters_and_clips() {
        assert_eq!(quoted("a\u{0}b"), "\"a\\0b\"");
        let huge = "x".repeat(10_000);
        let rendered = quoted(&huge);
        assert!(rendered.len() < 200, "an error body must stay small");
        assert!(
            rendered.ends_with('…'),
            "a clip must be visible: {rendered}"
        );
    }

    /// The hledger reason codes are a closed set the UI switches on.
    #[test]
    fn every_hledger_failure_has_its_own_reason_code() {
        let cases = [
            (HledgerError::NotFound, "notFound"),
            (
                HledgerError::TooOld {
                    found: crate::hledger::Version {
                        major: 1,
                        minor: 30,
                    },
                    min: crate::hledger::MIN_HLEDGER,
                },
                "tooOld",
            ),
            (HledgerError::Unrunnable, "unrunnable"),
            (
                HledgerError::TimedOut {
                    after: Duration::from_secs(30),
                },
                "timedOut",
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(hledger_reason(&error), expected);
            // Every one of them is a 501 with an actionable sentence, never a 500.
            let rendered = hledger_unavailable(&error);
            assert_eq!(
                rendered.status(),
                axum::http::StatusCode::NOT_IMPLEMENTED,
                "{error}"
            );
            assert!(rendered.to_string().contains("Preferences"), "{error}");
        }
    }

    /// The two field rules, and why they are two.
    ///
    /// A statement balance is written into a journal; a balance account becomes
    /// a positional argument to `hledger balance`. Only the second may not be
    /// option-shaped — and only the FIRST may be negative, which is the whole
    /// reason they are not one function.
    #[test]
    fn a_plain_field_refuses_what_could_not_be_one() {
        assert_eq!(
            plain_field(" 2945.05 ", "balance").as_deref(),
            Ok("2945.05")
        );
        for bad in [
            "",
            "   ",
            "a\nb",
            "a\u{0}b",
            &"x".repeat(MAX_FIELD_CHARS + 1),
        ] {
            assert!(
                plain_field(bad, "balance").is_err(),
                "{bad:?} must be refused"
            );
        }

        // A CREDIT-CARD statement balance is NEGATIVE, for example
        // `-3238.65`. Refusing a leading `-` here would make
        // the reconciliation unusable for exactly the accounts people most want
        // to reconcile.
        assert_eq!(
            plain_field("-3238.65", "balance").as_deref(),
            Ok("-3238.65")
        );
        assert_eq!(
            reconcile("-3238.65", Some("$-3238.65".to_string()))
                .difference
                .as_deref(),
            // In the commodity hledger reported, like every other field of the
            // reconciliation — see `reconcile`.
            Some("$0.00"),
            "a negative statement balance must reconcile"
        );

        // An hledger ARGUMENT is the option-shaped-sensitive one: a query takes
        // no `--` terminator, so hledger's own parser would read `-f` as a flag.
        assert_eq!(
            argument_field("assets:bank:checking", "account").as_deref(),
            Ok("assets:bank:checking")
        );
        assert!(argument_field("-f", "account").is_err());
        assert!(argument_field("--depth", "account").is_err());
    }

    /// **A balance account may not smuggle a `;` into the journal.**
    ///
    /// The account is written verbatim into the posting line `assertion_lines`
    /// appends, and an account name has no end-of-line comment: it runs to the
    /// two-space separator. So `assets:bank ; note` is not an account with a
    /// note attached, it is one account whose NAME contains a semicolon —
    /// verified against hledger 1.52, where `hledger accounts` lists
    /// `assets:bank ; note` beside `assets:bank`.
    ///
    /// `check_assertion` does not save us: a phantom account holds nothing, so a
    /// `$0` statement balance asserts truthfully against it, `hledger check`
    /// exits 0, and the line is committed. This is the defect that already
    /// reached a real journal through the rules-file door.
    #[test]
    fn a_balance_account_may_not_carry_a_comment() {
        let refused = argument_field("assets:bank ; note", "balance account")
            .expect_err("a `;` in an account name must be refused");
        let message = refused.to_string();
        // The message must teach WHY, not just say "invalid character": the
        // point the user has to learn is that it becomes part of the name.
        assert!(message.contains(";"), "{message}");
        assert!(message.contains("NAME"), "{message}");
        assert!(
            matches!(refused, AppError::BadRequest(_)),
            "a bad field is the caller's fault, not a 500"
        );

        // Two spaces in a row end the account name and start the amount.
        assert!(argument_field("assets:bank  checking", "balance account").is_err());

        // A newline would inject a whole journal LINE. `plain_field` already
        // refuses it as a control character; this pins that it stays refused
        // through the account validator too, since that is the one that guards
        // the write.
        assert!(argument_field("assets:bank\n2026-01-01 fake", "balance account").is_err());
        assert!(argument_field("assets:bank\tchecking", "balance account").is_err());

        // ...and the legitimate names all still pass. `#` is NOT refused: it
        // opens a comment only at the start of a line, and the account is always
        // written indented, so `assets:card #1234` round-trips intact through
        // hledger 1.52. Single interior spaces are ordinary in account names.
        for good in [
            "assets:bank:checking",
            "assets:card #1234",
            "expenses:home office",
            "liabilities:credit card:visa",
            "assets:banque:épargne",
        ] {
            assert_eq!(
                argument_field(good, "balance account").as_deref(),
                Ok(good),
                "{good:?} is a real account name and must pass"
            );
        }

        // Surrounding whitespace is trimmed rather than refused, as it is for
        // every other field — a pasted account name usually brings some.
        assert_eq!(
            argument_field("  assets:bank:checking  ", "balance account").as_deref(),
            Ok("assets:bank:checking")
        );
    }

    // -----------------------------------------------------------------------
    // The `--no-conf` lint
    // -----------------------------------------------------------------------

    /// A stand-in `Hledger` for building argv without running anything.
    ///
    /// `resolve` is the only public constructor and it spawns a process, so this
    /// reaches for the private fields directly — which is exactly what a
    /// same-crate test may do and an outside caller may not. Nothing here runs.
    fn argv_of(invocation: &Invocation) -> Vec<String> {
        invocation
            .argv()
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    /// **Every hledger invocation the import path builds passes `--no-conf`.**
    ///
    /// An argument-level lint rather than a behavioural test, deliberately. The
    /// behaviour it stands for is "a `hledger.conf` sitting above our working
    /// directory does not steer our subprocess", and proving *that* needs a
    /// hostile config file planted above the test runner's working directory —
    /// which is this repository, on a developer's machine and in CI. A test that
    /// writes `hledger.conf` into a parent of the checkout to prove a point is a
    /// test that breaks every other test in the run.
    ///
    /// So the property is enforced at the choke point
    /// ([`Invocation::argv`](crate::hledger::Invocation::argv)) and asserted
    /// here over the real builders. A new invocation added to this module fails
    /// this test only if it is also added to the list — which is the honest
    /// limit of an argument-level lint, and why the flag is prepended by
    /// construction rather than by anyone remembering to.
    ///
    /// The manual verification is in `docs/development/imports-internals.md`: a `hledger.conf` whose
    /// entire content is the word `balance` rewrites an unprotected
    /// `hledger import` into `balance import …`.
    #[test]
    fn every_import_invocation_disables_config_files() {
        let hledger = Hledger::for_tests(Path::new("/nonexistent/hledger"));
        let journal = Path::new("/j/main.journal");
        let rules = Path::new("/j/bank.csv.rules");
        let csv = Path::new("/j/bank.csv");
        let aliases = vec!["a=b".to_string()];

        // One entry per `.invoke(` in this module's production half, mirroring
        // each builder's own shape. `the_lint_covers_every_builder` below is what
        // keeps this list from silently falling behind.
        let built = vec![
            // `import_invocation` — shared by the preview, the dedup
            // measurement, the alias measurements and the catch-up.
            import_invocation(&hledger, journal, rules, csv, &aliases, ImportRun::Preview),
            import_invocation(&hledger, journal, rules, csv, &aliases, ImportRun::Catchup),
            // `print_json` — candidate scoring.
            hledger
                .invoke(alias_flags(&aliases))
                .args(["print".as_ref(), "-f".as_ref(), csv.as_os_str()])
                .arg("--rules")
                .arg(rules)
                .args(["-O", "json"]),
            // `verify_balance` — the journal and the proposal, through a pipe.
            hledger
                .invoke(["-f", "-", "balance"])
                .arg("assets:bank")
                .args(["--no-total", "--flat", "-O", "csv"]),
            // `check_assertion` — the same pipe, one commodity later.
            hledger.invoke(["-f", "-", "check"]),
        ];

        for invocation in &built {
            let argv = argv_of(invocation);
            assert_eq!(
                argv.first().map(String::as_str),
                Some(crate::hledger::NO_CONF),
                "{argv:?} must begin with {} — a config file can otherwise replace the command",
                crate::hledger::NO_CONF
            );
            assert_eq!(
                argv.iter()
                    .filter(|arg| *arg == crate::hledger::NO_CONF)
                    .count(),
                1,
                "{argv:?} should carry the flag exactly once"
            );
        }
    }

    /// The lint above mirrors each builder by hand, so this counts the builders
    /// and fails when a new one appears without a mirror.
    ///
    /// Reading this module's own source is unusual and is the point: the
    /// alternative is a list that is correct on the day it is written and quietly
    /// incomplete a month later, which for a security property is worse than no
    /// list. `Hledger::invoke` is the only way to construct an [`Invocation`]
    /// outside `ledgeline_core::hledger`, so counting its call sites counts the builders.
    #[test]
    fn the_lint_covers_every_builder() {
        /// How many `.invoke(` call sites `every_import_invocation_disables_config_files`
        /// mirrors. Bump this **and add the builder to that test** together.
        const MIRRORED: usize = 4;

        let source = include_str!("import_api.rs");
        let production = source
            .split_once("\n#[cfg(test)]\n")
            .map_or(source, |(before, _)| before);
        assert_eq!(
            production.matches(".invoke(").count(),
            MIRRORED,
            "a new hledger invocation was added to import_api.rs; mirror it in \
             `every_import_invocation_disables_config_files` so its argv is linted too"
        );
    }

    /// The flag goes in front of the SUBCOMMAND, not merely somewhere in the
    /// vector. A config file's own injected command word is prepended to the
    /// argument list, so a `--no-conf` sitting after `import` would be parsed
    /// only once the damage was already done.
    #[test]
    fn the_flag_precedes_the_subcommand() {
        let hledger = Hledger::for_tests(Path::new("/nonexistent/hledger"));
        let argv = argv_of(&import_invocation(
            &hledger,
            Path::new("/j/main.journal"),
            Path::new("/j/b.csv.rules"),
            Path::new("/j/b.csv"),
            &[],
            ImportRun::Preview,
        ));
        let flag = argv
            .iter()
            .position(|arg| arg == crate::hledger::NO_CONF)
            .expect("the flag");
        let import = argv.iter().position(|arg| arg == "import").expect("import");
        assert!(flag < import, "{argv:?}");
    }

    // -----------------------------------------------------------------------
    // `--ignore-assertions`: on the import, and on nothing else
    // -----------------------------------------------------------------------

    /// The import — preview AND write — disables assertion checking, and the
    /// flag precedes the subcommand because it is a general option.
    ///
    /// The behavioural half of this is
    /// `import_endpoints.rs::an_import_into_a_year_file_succeeds_despite_its_start_of_year_assertion`,
    /// which needs a real hledger. This is the argument-level half, and it is
    /// what a reader tempted to delete the flag will trip over first.
    #[test]
    fn the_import_ignores_assertions_and_the_flag_precedes_the_subcommand() {
        let hledger = Hledger::for_tests(Path::new("/nonexistent/hledger"));
        for run in [ImportRun::Preview, ImportRun::Catchup] {
            let argv = argv_of(&import_invocation(
                &hledger,
                Path::new("/j/2026/2026.journal"),
                Path::new("/j/b.csv.rules"),
                Path::new("/j/b.csv"),
                &[],
                run,
            ));
            let flag = argv
                .iter()
                .position(|arg| arg == IGNORE_ASSERTIONS)
                .unwrap_or_else(|| {
                    panic!(
                        "{argv:?} must carry {IGNORE_ASSERTIONS}: a target file's own assertions \
                         cannot be evaluated when it is read alone. See `import_invocation`."
                    )
                });
            let import = argv.iter().position(|arg| arg == "import").expect("import");
            assert!(flag < import, "{argv:?}: it is a general option");
        }
    }

    /// hledger 2 aligns imported amounts at column 53 unless told otherwise;
    /// the import asks it for 1.x's layout, so the bytes appended to a user's
    /// file look as they always did. 1.x rejects the flag, so it
    /// is passed to hledger 2 only.
    #[test]
    fn hledger_2_imports_keep_the_hledger_1_layout() {
        let argv_at = |major| {
            let hledger = Hledger::for_tests_at(
                Path::new("/nonexistent/hledger"),
                crate::hledger::Version { major, minor: 0 },
            );
            argv_of(&import_invocation(
                &hledger,
                Path::new("/j/main.journal"),
                Path::new("/j/b.csv.rules"),
                Path::new("/j/b.csv"),
                &[],
                ImportRun::Preview,
            ))
        };
        let v1 = argv_at(1);
        assert!(!v1.iter().any(|arg| arg.starts_with("--layout")), "{v1:?}");
        let v2 = argv_at(2);
        let layout = v2
            .iter()
            .position(|arg| arg == "--layout=hledger1")
            .unwrap_or_else(|| panic!("{v2:?} must ask hledger 2 for the 1.x layout"));
        let import = v2.iter().position(|arg| arg == "import").expect("import");
        assert!(import < layout, "{v2:?}: it is an import option");
    }

    /// **Nothing that reads a journal for a balance disables assertions.**
    ///
    /// The complement of the test above, and the one that keeps the flag from
    /// spreading. `verify_balance` and `check_assertion` read the ROOT, where an
    /// assertion is in the context it was written for and is therefore
    /// meaningful — a failure there is real information, and silencing it would
    /// turn "this journal does not hold together" into a confident number.
    #[test]
    fn no_balance_invocation_ignores_assertions() {
        let hledger = Hledger::for_tests(Path::new("/nonexistent/hledger"));
        let built = [
            // `verify_balance`
            hledger
                .invoke(["-f", "-", "balance"])
                .arg("assets:bank")
                .args(["--no-total", "--flat", "-O", "csv"]),
            // `check_assertion`
            hledger.invoke(["-f", "-", "check"]),
            // `print_json` — reads the CSV, never a journal.
            hledger
                .invoke(Vec::<&str>::new())
                .args(["print", "-f", "/j/b.csv", "--rules", "/j/b.csv.rules"])
                .args(["-O", "json"]),
        ];
        for invocation in &built {
            let argv = argv_of(invocation);
            assert!(
                !argv
                    .iter()
                    .any(|arg| arg == IGNORE_ASSERTIONS || arg == "-I"),
                "{argv:?} must NOT disable assertions"
            );
        }
    }

    // =======================================================================
    // The command line the GUI shows and the CLI runs
    // =======================================================================

    /// A dry-run request built from handles, for the renderer's tests.
    fn plan_request(balance: Option<&str>, account: Option<&str>) -> WireDryRunRequest {
        WireDryRunRequest {
            stage_id: "0123456789abcdef0123456789abcdef".to_string(),
            rules_id: "import/bank.csv.rules".to_string(),
            csv_path: "import/bank.csv".to_string(),
            journal_id: "2026/2026.journal".to_string(),
            balance: balance.map(str::to_string),
            balance_account: account.map(str::to_string),
            overrides: Vec::new(),
        }
    }

    /// Re-parse a rendered argv through the **same** clap derive `ledgeline
    /// import` itself uses, so a round-trip proves the two agree rather than
    /// proving that two hand-written lists happen to match.
    fn reparse(argv: &[String]) -> CliImport {
        use clap::{Args as _, FromArgMatches as _};
        assert_eq!(
            &argv[..2],
            ["ledgeline".to_string(), "import".to_string()],
            "a rendered command must be a `ledgeline import` invocation"
        );
        let matches = CliImport::augment_args(clap::Command::new("ledgeline-import"))
            .try_get_matches_from(
                std::iter::once("ledgeline-import".to_string()).chain(argv[2..].iter().cloned()),
            )
            .expect("the rendered command line parses");
        CliImport::from_arg_matches(&matches).expect("the parsed matches rebuild the arguments")
    }

    /// The minimal run: four handles and nothing else. Every optional flag is
    /// absent, because a flag that is always printed says nothing.
    #[test]
    fn a_rendered_command_names_only_the_choices_that_were_made() {
        let request = plan_request(None, None);
        let argv = cli_argv(&CliRun {
            input: "bank.csv",
            statement: None,
            plan: &request,
            root_journal: None,
            write_assertion: false,
            sort: false,
            dry_run: false,
            reviewed_edits: 0,
        });
        assert_eq!(
            argv,
            [
                "ledgeline",
                "import",
                "-i",
                "bank.csv",
                "-o",
                "import/bank.csv",
                "-r",
                "import/bank.csv.rules",
                "-j",
                "2026/2026.journal",
            ]
        );
        assert_eq!(
            cli_invocation(&CliRun {
                input: "bank.csv",
                statement: None,
                plan: &request,
                root_journal: None,
                write_assertion: false,
                sort: false,
                dry_run: false,
                reviewed_edits: 0,
            }),
            "ledgeline import -i bank.csv -o import/bank.csv -r import/bank.csv.rules \
             -j 2026/2026.journal"
        );
    }

    /// Every choice a run can carry reaches the command line, and the root
    /// journal appears exactly when it is not the file being written to — the
    /// two-journals distinction `Plan`'s own docs are about.
    #[test]
    fn a_rendered_command_names_every_choice_including_the_second_journal() {
        let request = plan_request(Some("2949.80"), Some("assets:bank:checking"));
        let argv = cli_argv(&CliRun {
            input: "Statement.xlsx",
            statement: None,
            plan: &request,
            root_journal: Some("main.journal"),
            write_assertion: true,
            sort: true,
            dry_run: true,
            reviewed_edits: 0,
        });
        assert_eq!(
            argv,
            [
                "ledgeline",
                "import",
                "-i",
                "Statement.xlsx",
                "-o",
                "import/bank.csv",
                "-r",
                "import/bank.csv.rules",
                "-j",
                "2026/2026.journal",
                "--root-journal",
                "main.journal",
                "--balance",
                "2949.80",
                "--balance-account",
                "assets:bank:checking",
                "--write-assertion",
                "--sort",
                "--dry-run",
            ]
        );
    }

    /// One account of a multi-account upload is named 1-based, and parses back
    /// to the statement the screen staged.
    #[test]
    fn a_chosen_statement_round_trips_through_clap() {
        let request = plan_request(None, None);
        let run = CliRun {
            input: "el.qbo",
            statement: Some(1),
            plan: &request,
            root_journal: None,
            write_assertion: false,
            sort: false,
            dry_run: false,
            reviewed_edits: 0,
        };
        let argv = cli_argv(&run);
        assert_eq!(argv[2..6], ["-i", "el.qbo", "--statement", "2"]);
        assert_eq!(reparse(&argv).statement, Some(2));
    }

    #[test]
    fn each_account_of_one_upload_defaults_to_its_own_csv() {
        assert_eq!(per_account_name("el.qbo", "7592"), "el-7592.qbo");
        assert_eq!(per_account_name("download", "7592"), "download-7592");
        assert_eq!(
            default_csv_path(&per_account_name("el.qbo", "7592"), None),
            "el-7592.csv"
        );
    }

    /// The whole point of the feature: the string the GUI SHOWS parses back into
    /// the flags the CLI would RUN. One builder, both ends, proved by clap's own
    /// derive rather than by inspection.
    #[test]
    fn a_rendered_command_round_trips_through_clap() {
        let request = plan_request(Some("-3238.65"), Some("liabilities:card"));
        let run = CliRun {
            input: "statement.qfx",
            statement: None,
            plan: &request,
            root_journal: Some("main.journal"),
            write_assertion: true,
            sort: true,
            dry_run: false,
            reviewed_edits: 0,
        };
        let parsed = reparse(&cli_argv(&run));

        // The four handles come back as paths naming the same files, relative to
        // the journal's own directory — which is where the panel says to run it.
        assert_eq!(parsed.input, Path::new("statement.qfx"));
        assert_eq!(parsed.output.as_deref(), Some(Path::new("import/bank.csv")));
        assert_eq!(
            parsed.rules.as_deref(),
            Some(Path::new("import/bank.csv.rules"))
        );
        assert_eq!(parsed.journal, Path::new("2026/2026.journal"));
        assert_eq!(
            parsed.root_journal.as_deref(),
            Some(Path::new("main.journal"))
        );
        assert_eq!(parsed.balance.as_deref(), Some("-3238.65"));
        assert_eq!(parsed.balance_account.as_deref(), Some("liabilities:card"));
        assert!(parsed.write_assertion);
        assert!(parsed.sort);
        assert!(!parsed.dry_run);

        // …and re-rendering the re-parsed run reproduces the string, so the loop
        // is closed rather than merely one-way.
        assert_eq!(
            cli_argv(&CliRun {
                input: "statement.qfx",
                statement: None,
                plan: &request,
                root_journal: parsed.root_journal.as_deref().and_then(Path::to_str),
                write_assertion: parsed.write_assertion,
                sort: parsed.sort,
                dry_run: parsed.dry_run,
                reviewed_edits: 0,
            }),
            cli_argv(&run)
        );
    }

    /// A name with a space in it is a real bank export (`Statement Feb 2026.xlsx`)
    /// and must survive being pasted into a shell. The argv is unquoted — it is
    /// handed to `Command::args`, which needs no quoting and must not receive
    /// any — and only the DISPLAY string carries the quotes.
    #[test]
    fn a_handle_with_a_space_is_quoted_only_for_display() {
        let request = plan_request(None, None);
        let run = CliRun {
            input: "Statement Feb 2026.xlsx",
            statement: None,
            plan: &request,
            root_journal: None,
            write_assertion: false,
            sort: false,
            dry_run: false,
            reviewed_edits: 0,
        };
        assert!(
            cli_argv(&run).contains(&"Statement Feb 2026.xlsx".to_string()),
            "argv carries the name as-is"
        );
        assert!(
            cli_invocation(&run).contains("'Statement Feb 2026.xlsx'"),
            "the display string quotes it: {}",
            cli_invocation(&run)
        );

        // An apostrophe is the one character single-quoting cannot carry, so it
        // is closed, escaped and reopened — the only shell-safe spelling.
        assert_eq!(shell_quote("Bob's bank.csv"), r"'Bob'\''s bank.csv'");
        // Nothing a shell would reinterpret is left bare.
        assert_eq!(shell_quote("a;rm -rf /"), "'a;rm -rf /'");
        // …and an ordinary handle is not decorated for nothing.
        assert_eq!(shell_quote("import/bank.csv"), "import/bank.csv");
    }

    /// The report lists are bounded, and the counts beside them are not.
    ///
    /// A user who reformatted their journal turns every row of a year's
    /// statement into a conflict, and a response body is not the place to put
    /// two thousand of them. Silently truncating would be worse than the size,
    /// so the totals are the true numbers and only the detail is clipped.
    #[test]
    fn the_id_report_clips_its_lists_but_never_its_counts() {
        let conflicts = MAX_ID_REPORTS + 5;
        let reconciliation = IdReconciliation {
            entries: String::new(),
            count: 0,
            flips: (0..conflicts)
                .map(|n| StatusFlip {
                    id: format!("FIT{n:05}"),
                    from: "pending",
                    to: "cleared",
                    new_status: Status::Cleared,
                    in_target: true,
                })
                .collect(),
            new: 0,
            unchanged: 0,
            conflicting: (0..conflicts)
                .map(|n| {
                    (
                        format!("FIT{n:05}"),
                        ledgeline_core::model::Tindex(1),
                        Vec::new(),
                    )
                })
                .collect(),
            held_behind_latest: 0,
        };

        let redactor = Redactor::default();
        let wire = reconciliation.wire(&redactor, true);
        assert_eq!(wire.status_changed.len(), MAX_ID_REPORTS);
        assert_eq!(
            wire.status_changed_total, conflicts,
            "the count is the truth"
        );
        assert_eq!(wire.conflicting.len(), MAX_ID_REPORTS);
        assert_eq!(wire.conflicting_total, conflicts);

        // A dry-run writes nothing, so nothing it reports was applied.
        assert!(
            reconciliation
                .wire(&redactor, false)
                .status_changed
                .iter()
                .all(|f| !f.applied)
        );
        assert!(wire.status_changed.iter().all(|f| f.applied));
    }

    /// A bank's own string comes back verbatim, and bounded.
    fn bare(rows: usize) -> BareProposal {
        BareProposal {
            marker: "2026-03-01".to_string(),
            entries: (1..=rows)
                .map(|n| {
                    format!("2026-02-{n:02} Row {n}\n    assets:bank  $-1\n    expenses:x\n\n")
                })
                .collect(),
            status: String::new(),
        }
    }

    #[test]
    fn dedup_skips_are_measured_before_the_id_filter_and_exclude_held_rows() {
        // Ten rows in the statement, six past the marker: four skipped.
        let skipped = skipped_by_dedup(6, 0, Some(&bare(10))).expect("some skipped");
        assert_eq!(skipped.count, 4);
        assert_eq!(skipped.older_than, "2026-03-01");
        // Three of the hidden four the journal already holds by id: they are
        // the id match's `unchanged`, not rows missing from the journal.
        assert_eq!(
            skipped_by_dedup(6, 3, Some(&bare(10))).map(|s| s.count),
            Some(1)
        );
        // All of them held: nothing to warn about.
        assert!(skipped_by_dedup(6, 4, Some(&bare(10))).is_none());
        // No dedup state: nothing could have been skipped.
        assert!(skipped_by_dedup(6, 0, None).is_none());
    }

    #[test]
    fn a_commit_refuses_when_id_matching_is_unavailable() {
        let redactor = Redactor::default();
        let refused = IdOutcome::Unavailable("line 3: bad amount".to_string())
            .refuse_unavailable(&redactor, "main.journal")
            .expect_err("refused");
        assert!(matches!(refused, AppError::BadRequest(_)));
        let message = refused.to_string();
        assert!(message.contains("nothing was imported"), "{message}");
        assert!(message.contains("line 3: bad amount"), "{message}");
        assert!(
            IdOutcome::Off
                .refuse_unavailable(&redactor, "main.journal")
                .is_ok()
        );
    }

    #[test]
    fn an_id_tag_is_spotted_in_text_the_parser_refused() {
        assert!(mentions_id_tag("2026-01-01 X  ; id:FIT1\n"));
        assert!(mentions_id_tag("2026-01-01 X\n    ; note, id:FIT1\n"));
        assert!(mentions_id_tag("    a  $1  ;id:9\n"));
        // An empty id is no id (hledger writes `id:` for a blank column).
        assert!(!mentions_id_tag("2026-01-01 X  ; id:\n"));
        assert!(!mentions_id_tag("2026-01-01 X  ; id:, other:1\n"));
        // Part of another tag's name, or outside a comment.
        assert!(!mentions_id_tag("2026-01-01 X  ; payid:7\n"));
        assert!(!mentions_id_tag("2026-01-01 id:7\n"));
    }

    #[test]
    fn a_reported_value_is_the_users_own_text_clipped() {
        assert_eq!(clipped("FIT0001"), "FIT0001");
        let long = "x".repeat(MAX_FIELD_CHARS * 2);
        let bounded = clipped(&long);
        assert_eq!(bounded.chars().count(), MAX_FIELD_CHARS + 1);
        assert!(
            bounded.ends_with('\u{2026}'),
            "the clip is visible: {bounded}"
        );
        // Multi-byte characters are counted as characters, not bytes, so a
        // clip can never land inside one.
        assert_eq!(clipped("kaffee-über"), "kaffee-über");
    }
}
