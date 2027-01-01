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
    ConvertNote, SourceFormat, StatementMeta, StatementSummary, Tabular,
};
use ledgeline_core::edit::Fingerprint;
use ledgeline_core::hledger_conf;
use ledgeline_core::journals::{self, JournalTarget};
use ledgeline_core::qb_journal::QbJournal;
use ledgeline_core::reimport::{self};
use ledgeline_core::rules::matching::{self, Candidate, Ranking, Score, Signals};
use ledgeline_core::rules::{self, Discovery, RulesDoc, RulesPath};
use ledgeline_core::vault::VaultError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::AppState;
// The import itself (plan, dry run, commit, and their wire) is
// `ledgeline_core::import::pipeline`, shared with bank sync; this module is its
// HTTP routes and `ledgeline import`.
use crate::alias_api::WireAlias;
use crate::app_dirs::AppDirs;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::hledger::{Hledger, HledgerError, Invocation, Output};
use crate::import_review::{self, WireRule, WireRulePreviewed};
use crate::location::JournalLocation;
use crate::prefs::{self, Prefs};
use crate::redact::Redactor;
use crate::reports_api::compute;
use crate::security::no_store_json as no_store;
use crate::stage::{self, CardsInPlay, Stage};
pub(crate) use ledgeline_core::import::pipeline::*;
use ledgeline_sync::runner::import::ends_with_suffix;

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

/// How many rules files are read and pre-filtered per upload.
///
/// The discovery scan already caps what it returns; this bounds the *parse* on
/// top of it, because stage 1 has to read and parse each candidate before it can
/// reject it. Two hundred small files is a fraction of a second and is what
/// discovery already permits.
const MAX_PREFILTERED: usize = 200;

/// Longest accepted `X-Ledgeline-Filename`, in bytes. Comfortably past any real
/// file name and short enough that a hostile header cannot make a response large
/// or a directory entry unwriteable.
const MAX_FILENAME_BYTES: usize = 255;

// ===========================================================================
// Response wire types (native, camelCase)
// ===========================================================================

/// `GET /api/import/capabilities` — what the screen may offer at all.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCapabilities {
    /// The engine imports run on: `native` (Ledgeline's own rules engine,
    /// which needs no hledger) unless the hidden `engine` preference asks
    /// for hledger and one is usable. A rules file the native engine
    /// refuses still goes to hledger when there is one.
    engine: &'static str,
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

// The shape checks and the rules-file resolution live in
// `ledgeline_sync::runner::import`, which bank sync's headless import uses
// too; these keep this module's own error type.
pub(crate) use ledgeline_sync::runner::import::quoted;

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

// ===========================================================================
// Security layers 2 and 3: resolution
// ===========================================================================

/// [`ledgeline_sync::runner::import::unresolved`]: the `404` every
/// resolution failure returns.
pub(crate) fn unresolved(what: &str, id: &str) -> AppError {
    ledgeline_sync::runner::import::unresolved(what, id).into()
}

/// [`ledgeline_sync::runner::import::resolve_rules`].
pub(crate) fn resolve_rules(discovery: &Discovery, id: &str) -> Result<RulesPath, AppError> {
    Ok(ledgeline_sync::runner::import::resolve_rules(
        discovery, id,
    )?)
}

// ===========================================================================
// hledger.conf — the second home an account alias can live in
// ===========================================================================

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

// ===========================================================================
// Handlers
// ===========================================================================

/// `GET /api/import/capabilities` — the engine, hledger, formats, target
/// journals.
pub(crate) async fn capabilities(State(state): State<AppState>) -> Result<Response, AppError> {
    let editable = state.editing_enabled();
    let snapshot = state.snapshot();
    // Through `compute`: resolving hledger spawns a process, which is exactly
    // the blocking work the semaphore and the blocking pool exist for.
    let aliases = state.clone();
    let Json(body) = compute(move || {
        let prefs = prefs::load(state.app_dirs());
        let resolved = crate::hledger::resolve(&prefs, state.app_dirs());
        let engine = match crate::ui_prefs::import_engine(&state) {
            ledgeline_core::import::engine::EnginePreference::Hledger if resolved.is_ok() => {
                "hledger"
            }
            _ => "native",
        };
        Ok(WireCapabilities {
            engine,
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
    if let Some(parsed) = detect_book(state, name, bytes) {
        return stage_qb_journal(state, name, bytes, parsed?);
    }
    let StagedStatement {
        id,
        stage: staged,
        tabular,
    } = stage_statement(state, name, bytes, statement)?;
    let chosen = (!tabular.statements.is_empty()).then_some(tabular.statement_index);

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
/// later. The parsed [`ledgeline_core::qb_journal::QbJournal`] is kept so the
/// follow-up routes (`qb_journal_api::preview`/`commit`) do not re-parse it,
/// and the bytes only of a format that can be read again with fixes.
///
/// `preview`/`candidates`/`statement` are left at their empty defaults:
/// `qb_journal_api::preview` is the dedicated route for the parsed groups and
/// which accounts are unmapped — recomputed against the journal's CURRENT
/// aliases on every call, which a value cached here at upload time could not
/// be.
fn stage_qb_journal(
    state: &AppState,
    name: &str,
    bytes: &[u8],
    parsed: QbJournal,
) -> Result<WireStage, AppError> {
    let format = parsed.source.stage_format();
    let file = crate::qb_journal_api::StagedFile::of(name, bytes, &parsed);
    let (id, _staged) = state.qb_stages().put(parsed, file).ok_or_else(|| {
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

/// Rank the candidate cards of `staged`, whose converted statement is `data`,
/// against the journal and the rules files as they are now: what staging does,
/// and what `POST /api/import/candidates` does again later.
///
/// Candidate scoring needs the journal's own directory to scan for rules
/// files. Without a journal there is nothing to score against — which is not
/// an error, just an empty list. Candidates are read by the native rules
/// engine; one it refuses is read by hledger when there is one.
fn rank_stage(state: &AppState, staged: &Stage, data: &Tabular) -> Ranked {
    let snapshot = state.snapshot();
    let Some(location) = snapshot.storage() else {
        return Ranked::default();
    };
    let engine = CandidateEngine {
        prefer: crate::ui_prefs::import_engine(state),
        app_dirs: state.app_dirs(),
        hledger: std::cell::OnceCell::new(),
    };
    // The same merged set the dry-run will use — both homes, config first — so a
    // candidate card's sample accounts are the accounts the import proposes. Two
    // different alias sets between the card and the preview would make the card
    // a lie about the very thing this feature exists to make visible.
    let aliases = AliasArguments::merge(
        aliases::arguments(&snapshot.journal),
        // One that can't be read stops the dry run, which says why; the
        // upload itself has nothing to refuse.
        conf_in_force(&location, &state.app_dirs().hledger_conf)
            .ok()
            .flatten()
            .map(|conf| conf.aliases)
            .unwrap_or_default(),
    )
    .merged;
    let hints = matching::NameHints::new(staged.upload_name(), account_hint(data));
    rank_candidates(&engine, &location, staged, data, &aliases, &hints)
}

/// The engines a candidate may be read by: the native one, and hledger,
/// resolved once and only if a candidate needs it.
struct CandidateEngine<'a> {
    prefer: ledgeline_core::import::engine::EnginePreference,
    app_dirs: &'a AppDirs,
    hledger: std::cell::OnceCell<Option<Hledger>>,
}

impl CandidateEngine<'_> {
    /// `hledger print` of `data` through `rules`, read natively where the
    /// engine runs the rules file.
    fn print(&self, data: &Path, rules: &Path, aliases: &[String]) -> Option<CandidatePrint> {
        use ledgeline_core::import::engine::{self, NativeInput, Printed};
        let bytes = std::fs::read(data).ok()?;
        let printed = engine::choose_print(
            self.prefer,
            &NativeInput {
                data,
                bytes: &bytes,
                rules,
                converted: true,
            },
            &mut engine::read_from_disk,
            aliases,
            || {
                self.hledger
                    .get_or_init(|| resolve_hledger(self.app_dirs).ok())
                    .clone()
            },
        );
        match printed {
            Printed::Native(journal) => Some(CandidatePrint::Native(journal)),
            Printed::Hledger(hledger) => {
                print_json(&hledger, data, rules, aliases).map(CandidatePrint::Json)
            }
            Printed::Failed(_) => None,
        }
    }
}

/// A candidate's transactions: the native engine's, or `hledger print -O
/// json`'s.
enum CandidatePrint {
    Native(Box<ledgeline_core::model::Journal>),
    Json(Value),
}

impl CandidatePrint {
    fn signals(&self, expected: Option<&str>) -> Option<Signals> {
        match self {
            Self::Native(journal) => Some(matching::signals_from_journal(journal, expected)),
            Self::Json(json) => matching::signals_from_hledger_json(json, expected).ok(),
        }
    }

    fn newest(&self) -> Option<String> {
        match self {
            Self::Native(journal) => journal
                .transactions
                .iter()
                .map(|txn| txn.date.clone())
                .max(),
            Self::Json(json) => newest_printed_date(json),
        }
    }

    /// The first couple of transactions, flattened for display.
    fn sample(&self) -> Vec<WireProposed> {
        /// Enough to recognise your own statement, few enough to render in a card.
        const SAMPLE_TXNS: usize = 2;
        match self {
            Self::Native(journal) => journal
                .transactions
                .iter()
                .take(SAMPLE_TXNS)
                .map(|txn| WireProposed {
                    date: txn.date.clone(),
                    description: txn.description.clone(),
                    postings: txn
                        .postings
                        .iter()
                        .map(|posting| posting.account.0.clone())
                        .collect(),
                })
                .collect(),
            Self::Json(json) => sample_from_json(json, SAMPLE_TXNS),
        }
    }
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
/// obviously-wrong so stage 2 is cheap; stage 2 reads the statement through
/// each of at most
/// [`MAX_SCORED_CANDIDATES`](matching::MAX_SCORED_CANDIDATES) survivors with
/// the native rules engine and derives the signals from the transactions.
/// A rules file the engine refuses is read by
/// `hledger print -f DATA --rules R -O json` instead, when hledger is here —
/// `-O json` precisely so no human-readable output is ever regex-scraped.
///
/// The pre-rank that decides *which* eight survivors get read is by
/// modification time, the same tie-break [`matching::rank`] applies afterwards:
/// a user with `checking-2024.csv.rules` and `checking-2025.csv.rules` is still
/// importing into the one they touched most recently.
fn rank_candidates(
    engine: &CandidateEngine<'_>,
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
            // The rules file is read by its real path; a vault with none
            // has no candidates to score.
            let printed = engine.print(&data, &found.path().local_path()?, aliases)?;
            let expected = pass
                .expected_commodity
                .clone()
                .or_else(|| statement_currency.clone());
            let signals = printed.signals(expected.as_deref())?.with_prefilter(&pass);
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
                    newest: printed.newest(),
                    sample: printed.sample(),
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

/// The first couple of transactions out of `hledger print -O json`, flattened
/// for display.
fn sample_from_json(json: &Value, count: usize) -> Vec<WireProposed> {
    json.as_array()
        .into_iter()
        .flatten()
        .take(count)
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
    let Json(body) = compute(move || Ok(run_dry_run(&state, &request)?)).await?;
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
            private_dir: None,
        },
    )?;
    let native = matches!(plan.engine, PlanEngine::Native(_));
    // hledger reads the rule from a copy of the rules file in a temp folder,
    // where an `include` would resolve against the wrong directory. The native
    // engine reads the copy in place of the real file, so its includes resolve.
    if !native && import_review::has_include(&plan.rules_doc) {
        return Ok(WireRulePreview::Failed(include_refusal(&request.rules_id)));
    }
    let (candidate, probe) = import_review::preview_rules(&plan.rules_doc, &request.rule)?;
    let proposals = if native {
        native_previews(&plan, &candidate, &probe)?
    } else {
        let slot = plan.staged.preview_slot();
        let proposals = hledger_previews(&plan, &slot, &candidate, &probe, &request.rules_id);
        plan.staged.discard(&slot);
        proposals?
    };
    match proposals {
        Ok(proposals) => compare_previews(state, &plan.redactor, &proposals),
        Err(failed) => Ok(WireRulePreview::Failed(failed)),
    }
}

/// A rule preview's three proposals on the native engine, in process: the
/// plan's own, and the rules file read with the candidate rule and with the
/// probe in place of what is on disk.
fn native_previews(
    plan: &Plan,
    candidate: &str,
    probe: &str,
) -> Result<Result<[String; 3], WireDryRunFailed>, AppError> {
    let runs = [
        propose(plan, Run::WithState, &plan.aliases.merged)?,
        propose_with_rules(plan, candidate)?,
        propose_with_rules(plan, probe)?,
    ];
    if let Some(failed) = runs.iter().find(|run| !run.ok) {
        return Ok(Err(WireDryRunFailed {
            ok: false,
            stderr: plan.redactor.apply(&failed.status),
        }));
    }
    Ok(Ok(runs.map(|run| run.entries)))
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
                scope.spawn(move || run(invoke(rules), "try a rule").map_err(AppError::from))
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

/// Run the three previews of [`rule_preview`] through hledger, in the run
/// directory `slot`.
fn hledger_previews(
    plan: &Plan,
    slot: &str,
    candidate: &str,
    probe: &str,
    rules_id: &str,
) -> Result<Result<[String; 3], WireDryRunFailed>, AppError> {
    let PlanEngine::Hledger(hledger) = &plan.engine else {
        return Err(AppError::Internal(
            "the hledger preview ran on a native plan".to_string(),
        ));
    };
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
    run_previews(
        rules,
        |rules| {
            import_invocation(
                hledger,
                &plan.target,
                rules,
                &csv,
                &plan.aliases.merged,
                ImportRun::Preview,
            )
        },
        &redactor,
    )
}

/// Compare a rule preview's three proposals (as the file is, with the rule,
/// with the probe) as the dry run counts them.
fn compare_previews(
    state: &AppState,
    redactor: &Redactor,
    proposals: &[String; 3],
) -> Result<WireRulePreview, AppError> {
    // The rows THIS import would write, as the dry run counts them: what the
    // journal already holds by id taken out.
    let snapshot = state.snapshot();
    let index = reimport::build_index(&snapshot.raw, reimport::ID_TAG);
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
    // The engine accepted the rule, but what it wrote is something our parser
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

/// A rule preview whose output the engine wrote but our parser refuses: the
/// failed shape, carrying the parser's (already redacted) complaint so the user
/// can see which value of their rule to fix.
pub(crate) fn unreadable_preview(error: &str) -> WireDryRunFailed {
    WireDryRunFailed {
        ok: false,
        stderr: format!(
            "the rules file accepted this rule, but what it produced could not be read back: \
             {error}"
        ),
    }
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
    let Json(body) = compute(move || Ok(run_commit(&state, &request)?)).await?;
    Ok(no_store(body))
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
    /// QuickBooks Online "Journal" report export, or a QIF/QMTF file. Ledgeline
    /// tells which from the file's contents and name, as the New Transactions
    /// screen does.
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
    /// Required for a CSV, OFX or spreadsheet `--input`. Refused for a
    /// QuickBooks Journal export, which is imported without a CSV.
    // An `Option` rather than a required path: which rule applies depends on
    // the file's content, which clap can't see while parsing. `cli_import`
    // decides.
    #[arg(short = 'o', long)]
    output: Option<PathBuf>,

    /// The hledger CSV rules file to import with.
    ///
    /// Required and refused for the same files as `--output`.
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

    /// Also give the entries imported before what they are missing of what the
    /// file says: a note, a check number, a class or tag, and whether each is
    /// reconciled. Only what is empty is filled. A date, a payee, a category,
    /// an amount or a note of your own is never changed.
    #[arg(long)]
    fill_details: bool,

    /// QIF and QMTF files only: import the rest of a file when some of its
    /// records can't be read (no date, an amount that isn't a number). Without
    /// it, such a file is refused with a list of those records, and nothing is
    /// written. With it, they are listed and left out.
    #[arg(long)]
    skip_problems: bool,

    /// Refuse to import if a note, a check number or a transaction in the file
    /// wouldn't be in the journal afterwards. Ledgeline counts them from the
    /// file's own lines and always says what is missing; with this it is an
    /// error, and nothing is written.
    ///
    /// For a CSV or a bank's file, that includes a note or a check number the
    /// rules file doesn't use. Refused for an export whose lines Ledgeline
    /// doesn't count.
    #[arg(long)]
    strict: bool,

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
    /// The check numbers and memos in the file's own lines, and which of them
    /// the rules file uses, a line each. Empty when the file has none.
    pub arrival: Vec<String>,
    /// As [`CliQbReport::filled`].
    pub filled: Vec<String>,
    /// As [`CliQbReport::incomplete`].
    pub incomplete: Option<String>,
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
    Csv(Box<CliImportReport>),
    QbJournal(Box<CliQbReport>),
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
    /// The records left out because they can't be read (`--skip-problems`).
    pub problems: Vec<ledgeline_core::qb_journal::ImportProblem>,
    /// What the source says is reconciled, and what the run does about it, one
    /// line per account. Empty for a source that doesn't say.
    pub reconciled: Vec<String>,
    /// What `--fill-details` adds to the entries already there, in words.
    /// Empty without it.
    pub filled: Vec<String>,
    /// How many of the new entries look like ones the journal has from
    /// elsewhere. They are added all the same.
    pub similar: usize,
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
    /// What the file's own lines hold and where it went, in words: from the
    /// journal's files once they are written, else from what would be. Empty
    /// for an export whose lines aren't counted.
    pub arrival: Vec<String>,
    /// `--strict` was given, and not everything is in the journal's files. Why
    /// the run fails though it wrote.
    pub incomplete: Option<String>,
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

    if let Some(parsed) = detect_book(state, &name, &bytes) {
        return cli_import_qb_journal(state, args, parsed?, &name, &journal_id, &root_id)
            .map(|report| CliRunReport::QbJournal(Box::new(report)));
    }
    cli_import_csv(state, args, &location, &journal_id, &root_id, &name, &bytes)
        .map(|report| CliRunReport::Csv(Box::new(report)))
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
    if args.skip_problems {
        return Err(AppError::BadRequest(
            "--skip-problems only applies to a QIF or QMTF file; this input is not one."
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
    if args.strict
        && ledgeline_core::convert::detect(name, bytes).is_ok_and(SourceFormat::is_spreadsheet)
    {
        return Err(AppError::BadRequest(
            "--strict compares the journal with the file's own lines, and a spreadsheet has none; \
             save it as a CSV, or leave --strict out."
                .to_string(),
        ));
    }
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
        private_dir: None,
    };
    let mut command = cli_invocation(&CliRun {
        input: name,
        statement: chosen,
        plan: &request,
        root_journal: (root_id != request.journal_id).then_some(root_id),
        write_assertion: args.write_assertion,
        sort: args.sort,
        dry_run: args.dry_run,
        reviewed_edits: 0,
    });
    if args.strict {
        command.push_str(" --strict");
    }
    if args.fill_details {
        command.push_str(" --fill-details");
    }

    let filled = |ids: Option<&WireIdMatches>, done: bool| {
        let counts = ids
            .filter(|_| args.fill_details)
            .map(|ids| &ids.fill.counts);
        counts.map_or_else(Vec::new, |counts| {
            let added = counts.added(done);
            let added =
                added.unwrap_or_else(|| "nothing is missing from the entries you have".to_string());
            std::iter::once(added).chain(counts.left()).collect()
        })
    };
    let (count, status, balance, arrival, ids) = match run_dry_run(state, &request)? {
        WireDryRun::Failed(failed) => {
            return Err(AppError::BadRequest(format!(
                "the import preview failed and nothing was written:\n{}",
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
            if let Some(check) = proposal.arrival.as_ref().filter(|_| args.strict)
                && !check.is_complete()
            {
                return Err(AppError::BadRequest(format!(
                    "the rules file {} doesn't use everything in this file, so nothing was \
                     written:\n{}",
                    quoted(&request.rules_id),
                    check.missing_report().join("\n")
                )));
            }
            let balance = proposal
                .balance
                .as_ref()
                .map(|balance| format!("{} matches the journal", balance.computed));
            (
                proposal.count,
                proposal.status,
                balance,
                proposal.arrival,
                proposal.id_matches,
            )
        }
    };

    if args.dry_run {
        return Ok(CliImportReport {
            command,
            status,
            count,
            balance,
            arrival: told(arrival.as_ref(), false),
            filled: filled(ids.as_ref(), false),
            incomplete: None,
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
            fill_details: args.fill_details,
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
        // A file with nothing to count, or whose rows were all there already,
        // is as complete as it can be.
        incomplete: (args.strict && arrival.is_some())
            .then(|| incomplete(commit.arrival.as_ref(), commit.arrival_failed.as_deref()))
            .flatten(),
        arrival: match &commit.arrival_failed {
            Some(why) => vec![unread_again(why)],
            None => told(commit.arrival.as_ref(), true),
        },
        filled: filled(commit.id_matches.as_ref(), true),
        written: Some(CliImportWritten {
            csv: commit.csv_written,
            journal: commit.journal_written,
            imported: commit.imported,
            in_order: commit.ordering.in_order || sorted.is_some(),
            sorted,
        }),
    })
}

/// [`audit_rows::report`](ledgeline_core::import::audit_rows::report) of a check
/// there may not be.
fn told(check: Option<&ledgeline_core::import::audit::Check>, saved: bool) -> Vec<String> {
    check.map_or_else(Vec::new, |check| {
        ledgeline_core::import::audit_rows::report(check, saved)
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

    if !parsed.problems.is_empty() && !args.skip_problems {
        return Err(unread_refusal(&parsed.problems));
    }

    if args.strict && parsed.raw.is_none() {
        return Err(AppError::BadRequest(format!(
            "--strict compares the journal with the file's own lines, and Ledgeline doesn't count \
             those of a {}; leave it out.",
            export_noun(parsed.source)
        )));
    }

    let requested = crate::qb_journal_api::parse_mode(args.names.as_deref())?;
    let list = args
        .account_list
        .as_deref()
        .map(cli_account_list)
        .transpose()?;
    let journal = Arc::clone(&state.snapshot().raw);
    let parsed = crate::qb_journal_api::under_earlier_ids(&parsed, &journal).unwrap_or(parsed);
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
            fill_details: args.fill_details,
            skip_problems: args.skip_problems,
            strict: args.strict,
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

    let scope = crate::qb_journal_api::UpdateScope::all_if(args.update_changed);
    let naming = crate::qb_journal_api::Naming {
        batch,
        declaring,
        list: list_ref,
        fill: args.fill_details,
        ..Default::default()
    };
    let report =
        crate::qb_journal_api::classify_report(state, &parsed, Some(mode), &naming, &scope)?;
    if let Some(check) = report.arrival.as_ref().filter(|_| args.strict)
        && !check.is_complete()
    {
        return Err(AppError::BadRequest(format!(
            "not everything in this file would be in the journal, so nothing was written:\n{}",
            check.missing_report().join("\n")
        )));
    }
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
            problems: parsed.problems,
            reconciled: report.marks.sentences(),
            filled: report
                .fill
                .map_or_else(Vec::new, |fill| fill.sentences(false)),
            similar: report.similar,
            updatable: report.updatable,
            names: mode.as_str(),
            account_list,
            declared: naming
                .batch
                .declare
                .iter()
                .map(|decl| decl.name.clone())
                .collect(),
            tagged: naming
                .batch
                .changes
                .iter()
                .map(|change| change.account.clone())
                .collect(),
            left_alone: naming
                .batch
                .skipped
                .iter()
                .map(|skip| (skip.account.clone(), skip.reason.clone()))
                .collect(),
            arrival: report
                .arrival
                .map(|check| check.report(false))
                .unwrap_or_default(),
            incomplete: None,
            written: None,
        });
    }

    let commit = crate::qb_journal_api::commit_journal(
        state,
        &parsed,
        Some(mode),
        &naming,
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
        problems: parsed.problems,
        reconciled: commit.marks.sentences(),
        filled: commit
            .filled
            .map_or_else(Vec::new, |fill| fill.sentences(true)),
        similar: report.similar,
        updatable: report.updatable,
        names: mode.as_str(),
        account_list,
        declared: commit.declared.declared,
        tagged: commit.declared.tagged,
        left_alone: commit
            .declared
            .skipped
            .into_iter()
            .map(|skip| (skip.account, skip.reason))
            .collect(),
        incomplete: args
            .strict
            .then(|| incomplete(commit.arrival.as_ref(), commit.arrival_failed.as_deref()))
            .flatten(),
        arrival: match (commit.arrival, commit.arrival_failed) {
            (Some(check), _) => check.report(true),
            (None, Some(why)) => vec![unread_again(&why)],
            (None, None) => Vec::new(),
        },
        written: Some(CliQbWritten {
            journals,
            imported: commit.imported,
            updated: commit.updated,
            in_order: commit.ordering.in_order || sorted.is_some(),
            sorted,
        }),
    })
}

fn unread_again(why: &str) -> String {
    format!("couldn't be checked afterwards: {why}")
}

/// Why a `--strict` run that wrote has failed, or `None`. `failed` is why the
/// journal couldn't be looked in: then nothing is known to be missing.
fn incomplete(
    arrival: Option<&ledgeline_core::import::audit::Check>,
    failed: Option<&str>,
) -> Option<String> {
    if let Some(why) = failed {
        return Some(format!(
            "the import was written, but whether everything in the file is in the journal \
             couldn't be checked afterwards (--strict): {why}"
        ));
    }
    let complete = arrival.is_none_or(ledgeline_core::import::audit::Check::is_complete);
    (!complete).then(|| {
        "the import was written, but not everything in the file could be found in the journal \
         afterwards (--strict)"
            .to_string()
    })
}

/// Every record a file holds that can't be read. A script has nobody to ask
/// whether the rest is worth having without them, so it has to say so.
fn unread_refusal(problems: &[ledgeline_core::qb_journal::ImportProblem]) -> AppError {
    let (count, them) = match problems.len() {
        1 => ("1 record".to_string(), "it"),
        many => (format!("{many} records"), "them"),
    };
    let list: Vec<String> = problems
        .iter()
        .map(|problem| format!("  {}", problem.to_string().replace('\n', "\n  ")))
        .collect();
    AppError::BadRequest(format!(
        "{count} in this file can't be read, so nothing was written:\n{}\nCorrect {them} in the \
         file, or give --skip-problems to import the rest without {them}.",
        list.join("\n")
    ))
}

/// The switches [`qb_cli_invocation`] echoes.
struct QbCliFlags<'a> {
    sort: bool,
    dry_run: bool,
    update_changed: bool,
    fill_details: bool,
    skip_problems: bool,
    strict: bool,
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
        fill_details,
        skip_problems,
        strict,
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
    if fill_details {
        argv.push("--fill-details".to_string());
    }
    if skip_problems {
        argv.push("--skip-problems".to_string());
    }
    if strict {
        argv.push("--strict".to_string());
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
             journal's own directory, not a symlink or a directory, UTF-8 text, and no larger than \
             {} KiB",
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
    use ledgeline_core::decimal::{Dec, MAX_RENDER_PLACES};
    use ledgeline_core::import::ImportError;
    use ledgeline_core::import::validate_relative_id;
    use ledgeline_core::model::Status;
    use ledgeline_core::vault::VaultPath;
    use std::time::Duration;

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
        let balance = |csv: &str| balance_from_csv(csv, "assets:bank:checking");
        assert_eq!(balance(csv).as_deref(), Some("$2945.05"));
        // hledger's match ignores case, so another account's row may come back.
        assert_eq!(balance(&csv.replace("assets", "Assets")), None);
        let two = "\"account\",\"balance\"\n\"assets:bank:checking\",\"$1.00, 3 AAPL\"\n";
        assert_eq!(balance(two).as_deref(), Some("$1.00, 3 AAPL"));
        // A query that matched nothing is a real answer, not a zero.
        assert_eq!(balance("\"account\",\"balance\"\n"), None);
        assert_eq!(balance(""), None);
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
            let Err(ImportError::BadRequest(message)) = resolve_destination(&location, refused)
            else {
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
            matches!(refused, ImportError::BadRequest(_)),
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
            // `verify_balance` again — whether the account exists at all.
            hledger.invoke(["-f", "-", "accounts"]),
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
        const MIRRORED: usize = 5;

        // The builders live in this module and in the core pipeline it wraps.
        let sources = [
            include_str!("import_api.rs"),
            include_str!("../../ledgeline-core/src/import/pipeline.rs"),
        ];
        let builders: usize = sources
            .iter()
            .map(|source| {
                source
                    .split_once("\n#[cfg(test)]\n")
                    .map_or(*source, |(before, _)| before)
                    .matches(".invoke(")
                    .count()
            })
            .sum();
        assert_eq!(
            builders, MIRRORED,
            "a new hledger invocation was added to the import; mirror it in \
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
            private_dir: None,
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
            rows: Vec::new(),
            missing: Vec::new(),
            listed: Vec::new(),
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
        assert!(matches!(refused, ImportError::BadRequest(_)));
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
