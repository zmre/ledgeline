//! The HTTP surface for the QuickBooks Online **Journal** report import.
//!
//! It also serves every whole-book import: anything
//! `ledgeline_core::book_import` recognises (QuickBooks, QIF …) is parsed to
//! the same [`QbJournal`] and staged, previewed and committed here. The
//! preview names the source (`source`, `sourceLabel`) so the panel and the
//! messages below can say which. The type and route names keep "Qb".
//!
//! This is a second import pipeline beside `import_api`'s CSV/OFX one — the
//! report is multi-row-per-transaction and already double-entry, so it cannot
//! go through `hledger import` at all (see `ledgeline_core::qb_journal`'s
//! module docs). Nothing here runs a subprocess. A parsed export is turned
//! into real [`Transaction`]s and written with
//! [`JournalEditor::add_transaction`](ledgeline_core::edit::JournalEditor::add_transaction),
//! the same capability the manual "add transaction" editor uses.
//!
//! Three routes, and only the last two live here (`import_sources_api` has the
//! ones a mapping screen asks besides):
//!
//! - `POST /api/import/stage` (an existing route, modified in `import_api.rs`:
//!   [`qb_journal::detect`] is checked before the ordinary CSV/spreadsheet
//!   dispatch, and `import_api::stage_qb_journal` parses eagerly and stages
//!   the result in [`QbStageArea`] — see that function's own docs for why the
//!   *parsed* [`QbJournal`] is what gets staged rather than the raw bytes).
//! - `GET /api/import/qb-journal/{stageId}` ([`preview`]) — re-report a staged
//!   upload's parsed groups and which accounts are still unmapped, without
//!   writing anything. A client calls this again after adding an alias
//!   through the *existing* `PUT /api/aliases/{*journalId}` route (the
//!   "narrow alias exception": this module does not grow a second way
//!   to write one).
//! - `POST /api/import/qb-journal/commit` ([`commit`]) — write. Refuses while
//!   any account is unmapped, naming them; otherwise writes every id the
//!   journal does not already hold, skips ids it holds identically, and
//!   reports (never overwrites) ids it holds differently — the same "ask,
//!   don't guess" and "a hand-edit outranks a re-download" policies the CSV
//!   path's [`reimport`] already encodes, reused rather than re-derived.
//!   Unless the request sets `updateChanged` (every such id) or `updateIds`
//!   (just those): then they are replaced in place with the export's version
//!   (see [`replacement_for`] and [`UpdateScope`]). Off by default,
//!   because the usual reason an imported transaction differs is that its
//!   unknown accounts were categorized by hand afterwards.
//!
//! # No `journalId`
//!
//! CSV import writes to exactly one file the user names, because
//! `hledger import` is pointed at one target. This pipeline writes through
//! [`JournalEditor::add_transaction`] with
//! [`InsertPosition::DateOrdered`](ledgeline_core::edit::InsertPosition::DateOrdered),
//! which already decides — per transaction, from the journal's own chronology
//! — which `include`d file receives each row. There is no single destination
//! to name, so the commit request below carries only a `stageId`.
//!
//! # No absolute path is ever echoed
//!
//! Same rule as every other route in this crate. Nothing here reads a
//! client-supplied path at all (there is no `journalId`/`csvPath` to resolve);
//! the only paths in play are the journal's own `source_files`, and every one
//! that could reach a response goes through [`journal_handle`] (a relative,
//! forward-slash handle) first.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as AxumPath, Query, State};
use axum::response::Response;
use ledgeline_core::accounts::tags::AccountChange;
use ledgeline_core::edit::InsertPosition;
use ledgeline_core::holdings::Currencies;
use ledgeline_core::import::audit::Check;
use ledgeline_core::import::details;
use ledgeline_core::import::sources;
use ledgeline_core::journal_text;
use ledgeline_core::model::{
    AccountName, Amount, Commodity, Cost, CostKind, Journal, Posting, PostingType, SourcePos,
    Status, Tindex, Transaction,
};
use ledgeline_core::qb_accounts::{self, AccountList, NameMode};
use ledgeline_core::qb_import;
use ledgeline_core::qb_journal::{
    ImportSource, ImportStatus, QbJournal, QbPosting, QbTransaction, RecordFix, SourceAccountKind,
    Units,
};
use ledgeline_core::qif_import;
use ledgeline_core::reconcile;
use ledgeline_core::reimport::{self, RowClassification};
use ledgeline_core::reports::{
    AccountType, AccountTypes, KpiRole, account_decls, account_decls_from, declared_kpi_roles,
    declared_types, kpi_resolver,
};
use ledgeline_core::review::is_unknown;
use ledgeline_core::sort;
use ledgeline_core::source_names::{self, Choice, SourceNames};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::AppState;
use crate::edit_api::{self, infer_style, json_body};
use crate::error::{AppError, editing_disabled};
use crate::import_api::{self, WireMove};
use crate::import_arrival::{self, WireBalance};
use crate::import_details::WireFill;
use crate::import_fixes::{ProblemIds, WireFix, WireProblems};
use crate::import_marks::{self, Marks, PlannedMarks, WireMarks};
use crate::import_review::{StagedEdit, StagedText, WireQbOverride};
use crate::import_similar::{self, SameAs, WireSame, WireSimilar};
use crate::import_transfers::{self, Around, Join, Maybe, PartOf};
use crate::qb_accounts_api::{DeclareBatch, WireQbDeclared};
use crate::redact::Redactor;
use crate::review_api::BatchEditIn;
use crate::security::no_store_json as no_store;
use crate::stage::StageId;

/// How many staged QuickBooks Journal uploads one session keeps, oldest first.
///
/// The same reasoning as `stage::MAX_LIVE_STAGES`: nobody legitimately drops
/// more than a couple of exports without committing one, and this bounds how
/// many parsed exports a client that never commits can make this process
/// hold.
const MAX_LIVE_QB_STAGES: usize = 8;

/// How many parsed transactions one preview response samples. Same number as
/// `import_api::PREVIEW_ROWS`, for the same reason: enough to recognise your
/// own data, not enough to turn a big export into a browser-choking body.
const SAMPLE_TRANSACTIONS: usize = 20;

// ===========================================================================
// Staging: the parsed export, in memory
// ===========================================================================

/// One staged QuickBooks Journal upload: its already-parsed
/// [`QbJournal`], held in memory.
///
/// Unlike `stage::Stage`, which holds a CSV `hledger` must read from a real
/// file, nothing here is ever handed to a subprocess: this pipeline never
/// shells out. `import_api::stage_qb_journal` parses once, at upload time
/// (so a truncated export is refused immediately, by name, rather than staged
/// and refused later), and every route below reads the same parse — there is
/// no second reader that could come to disagree with the first about what the
/// bytes mean.
#[derive(Debug)]
pub(crate) struct QbStage {
    /// Replaced whole when the user corrects the file and reads it again
    /// (`import_sources_api::reread`).
    journal: Mutex<Arc<QbJournal>>,
    /// The file it was read from, for a format whose records can be fixed.
    file: Mutex<Option<StagedFile>>,
    /// The file read with the last fixes asked for.
    fixed: Mutex<Option<(Vec<RecordFix>, Arc<QbJournal>)>>,
    /// The last [`import_arrival::before`], and what it was about.
    arrival: Mutex<Option<Arrival>>,
    /// The QuickBooks Account List given alongside the export, if any, and
    /// the file name it came in as. Replaced or removed by its own route
    /// (`qb_accounts_api`); every preview, declaration and commit reads the
    /// current one.
    account_list: Mutex<Option<StagedList>>,
}

#[derive(Debug, Clone)]
struct Arrival {
    parsed: Arc<QbJournal>,
    journal: axum::http::HeaderValue,
    /// What each entry goes with in the journal, and each account of the
    /// export's is there: both depend on what the names were said to be.
    goes_with: Vec<GoesWith>,
    accounts: Vec<Option<String>>,
    check: Option<Check>,
}

/// Whether an entry of the export is one that the journal has from somewhere
/// else, how it is joined with one, and which.
type GoesWith = (bool, Option<bool>, Option<PartOf>);

/// An upload, kept so that it can be read again with fixes.
#[derive(Debug, Clone)]
pub(crate) struct StagedFile {
    name: String,
    bytes: Arc<[u8]>,
}

impl StagedFile {
    /// `bytes`, if `parsed`, what they were read as, is a format whose records
    /// can be fixed.
    pub(crate) fn of(name: &str, bytes: &[u8], parsed: &QbJournal) -> Option<Self> {
        (parsed.source == ImportSource::Qif).then(|| Self {
            name: name.to_string(),
            bytes: bytes.into(),
        })
    }
}

/// An Account List held with a stage.
#[derive(Debug, Clone)]
pub(crate) struct StagedList {
    pub(crate) name: String,
    pub(crate) list: Arc<AccountList>,
}

impl QbStage {
    /// The parsed export.
    pub(crate) fn journal(&self) -> Arc<QbJournal> {
        Arc::clone(&self.journal.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Hold `journal`, the same export read again from `file`, instead.
    pub(crate) fn set_journal(&self, journal: QbJournal, file: Option<StagedFile>) {
        *self.file.lock().unwrap_or_else(PoisonError::into_inner) = file;
        *self.fixed.lock().unwrap_or_else(PoisonError::into_inner) = None;
        *self.journal.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(journal);
    }

    /// The export with `fixes`, and what each of its unreadable records is
    /// called in one. What `held` has under the ids of an earlier version has those.
    ///
    /// # Errors
    /// `400` for a fix that makes no sense, or for any fix of a format that
    /// takes none.
    pub(crate) fn journal_with(
        &self,
        fixes: &[WireFix],
        held: &Journal,
    ) -> Result<(Arc<QbJournal>, ProblemIds), AppError> {
        let (parsed, ids) = self.fixed_with(fixes)?;
        let parsed = under_earlier_ids(&parsed, held).map_or(parsed, Arc::new);
        Ok((parsed, ids))
    }

    fn fixed_with(&self, fixes: &[WireFix]) -> Result<(Arc<QbJournal>, ProblemIds), AppError> {
        let journal = self.journal();
        let ids = ProblemIds::of(&journal);
        let fixes = ids.resolve(fixes)?;
        if fixes.is_empty() {
            return Ok((journal, ids));
        }
        let mut held = self.fixed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, fixed)) = held.as_ref()
            && *known == fixes
        {
            return Ok((Arc::clone(fixed), ids));
        }
        let file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(file) = file.as_ref() else {
            return Err(AppError::BadRequest(format!(
                "a record of a {} can't be fixed here; correct the file and read it again",
                import_api::export_noun(journal.source)
            )));
        };
        let fixed = qif_import::parse_and_import_with(&file.name, &file.bytes, &fixes)
            .map_err(|error| AppError::BadRequest(error.to_string()))?;
        let fixed = Arc::new(fixed);
        *held = Some((fixes, Arc::clone(&fixed)));
        Ok((fixed, ids))
    }

    /// What an import now would leave out of `built`, from the last answer if
    /// neither the export nor the journal is another.
    fn arrival(
        &self,
        parsed: &Arc<QbJournal>,
        snapshot: &crate::Snapshot,
        built: &[Classified],
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Check>, AppError> {
        let goes_with = |row: &Classified| {
            let joined = row.join.as_ref().map(|join| *join == Join::Into);
            (row.same.is_some(), joined, row.part_of.clone())
        };
        let goes_with: Vec<GoesWith> = built.iter().map(goes_with).collect();
        let accounts: Vec<Option<String>> =
            parsed.sources.keys().map(|name| resolve(name)).collect();
        let mut held = self.arrival.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = held.as_ref()
            && Arc::ptr_eq(&known.parsed, parsed)
            && known.journal == snapshot.etag
            && known.goes_with == goes_with
            && known.accounts == accounts
        {
            return Ok(known.check.clone());
        }
        let index = reimport::build_index(&snapshot.raw, reimport::ID_TAG);
        let check = import_arrival::before(
            parsed,
            &snapshot.raw,
            &index,
            built,
            |_| false,
            |_| false,
            resolve,
        )?;
        *held = Some(Arrival {
            parsed: Arc::clone(parsed),
            journal: snapshot.etag.clone(),
            goes_with,
            accounts,
            check: check.clone(),
        });
        Ok(check)
    }

    /// The Account List given with this export, if any.
    pub(crate) fn account_list(&self) -> Option<StagedList> {
        self.account_list
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Hold `list` with this export (or let go of the one held, for `None`).
    pub(crate) fn set_account_list(&self, list: Option<StagedList>) {
        *self
            .account_list
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = list;
    }
}

/// `parsed` under the ids that `held` has its entries by. See
/// [`qb_import::under_earlier_ids`].
pub(crate) fn under_earlier_ids(parsed: &QbJournal, held: &Journal) -> Option<QbJournal> {
    if parsed.earlier_ids.is_empty() {
        return None;
    }
    qb_import::under_earlier_ids(parsed, &reimport::build_index(held, reimport::ID_TAG))
}

/// The per-session staging area for QuickBooks Journal uploads. One per
/// [`AppState`], shared by every clone of it — see `stage::StageArea`'s own
/// docs for why this has to be per-session.
#[derive(Debug, Default)]
pub(crate) struct QbStageArea {
    inner: Mutex<Vec<(StageId, Arc<QbStage>)>>,
}

impl QbStageArea {
    /// Stage `journal` and hand back its handle, or `None` if the OS CSPRNG
    /// refused to mint one (see `StageId::mint`).
    pub(crate) fn put(
        &self,
        journal: QbJournal,
        file: Option<StagedFile>,
    ) -> Option<(StageId, Arc<QbStage>)> {
        let id = StageId::mint()?;
        let stage = Arc::new(QbStage {
            journal: Mutex::new(Arc::new(journal)),
            file: Mutex::new(file),
            fixed: Mutex::new(None),
            arrival: Mutex::new(None),
            account_list: Mutex::new(None),
        });
        let mut area = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        area.push((id.clone(), Arc::clone(&stage)));
        // Evict from the front, so the stage a user is actively working with
        // (always the newest) is the last one to go — same rule
        // `stage::StageArea::put` follows.
        while area.len() > MAX_LIVE_QB_STAGES {
            area.remove(0);
        }
        Some((id, stage))
    }

    /// Forget every stage: the books they were for were closed.
    pub(crate) fn clear(&self) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// The stage `id` names, or `None`. The only id → stage resolution, by
    /// exact equality against a map this process built — see `StageId`'s own
    /// docs for why that is the whole of the security argument.
    pub(crate) fn get(&self, id: &StageId) -> Option<Arc<QbStage>> {
        let area = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        area.iter()
            .find(|(known, _)| known == id)
            .map(|(_, stage)| Arc::clone(stage))
    }
}

// ===========================================================================
// Wire types
// ===========================================================================

/// `GET /api/import/qb-journal/{stageId}` — a staged export's parsed groups,
/// its date-format guess, and which accounts are still unmapped.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbPreview {
    stage_id: String,
    /// `rename` or `keep`: the mode this preview was built in.
    mode: &'static str,
    /// The mode the journal suggests when none is asked for
    /// ([`qb_accounts::default_mode`]).
    default_mode: &'static str,
    /// Whether keep mode is offered at all: QuickBooks only.
    can_keep: bool,
    /// The Account List given with the export, and how it lines up with it.
    account_list: Option<crate::qb_accounts_api::WireQbAccountList>,
    /// Keep mode: what would be declared. `null` in rename mode.
    keep: Option<crate::qb_accounts_api::WireQbKeep>,
    /// Rename mode with an Account List: the type and tags a NEW target
    /// account of each unmapped QuickBooks account would be declared with.
    list_types: std::collections::BTreeMap<String, crate::qb_accounts_api::WireQbListType>,
    /// The app or format the export came from, in the stage response's own
    /// `format` vocabulary (`quickbooks-journal`, `qif` …), plus the name a
    /// person reads (`QuickBooks`, `QIF`). The same panel serves
    /// every whole-book import.
    source: &'static str,
    source_label: &'static str,
    transaction_count: usize,
    posting_count: usize,
    date_format: WireQbDateFormat,
    /// Distinct QuickBooks account names no plain alias in the journal maps,
    /// in first-seen order (rename mode), or that still need a declaration
    /// (keep mode, parents first). Non-empty blocks a commit — see the module
    /// docs.
    unmapped_accounts: Vec<String>,
    /// A suggested journal account for each unmapped one that the export
    /// lets Ledgeline derive ([`qb_import::suggest_accounts`]). The
    /// mapping step pre-fills these for the user to review; nothing is
    /// written until they save.
    suggested_accounts: std::collections::BTreeMap<String, String>,
    /// A clipped sample of the parsed transactions, so a person can recognise
    /// their own data.
    sample: Vec<WireQbSample>,
    /// Every name the export uses: what it is, how much it is used, and the
    /// account it is or could be.
    sources: Vec<crate::import_sources_api::WireSource>,
    /// What a commit would do right now, classified by id against the
    /// journal. `null` while any account is unmapped: nothing can be built
    /// (and therefore nothing classified) without a resolved account.
    id_matches: Option<WireQbIdMatches>,
    /// How many entries a review would cover. `null` when `idMatches` is.
    review: Option<WireReviewCounts>,
    /// The records of the file that can't be read, and so are in nothing
    /// above: a commit leaves them out.
    #[serde(flatten)]
    problems: WireProblems,
    /// What the source says is reconciled, and what a commit does about it.
    #[serde(flatten)]
    marks: WireMarks,
    /// What a commit with `fillDetails` adds to what the journal holds already.
    /// `null` when `idMatches` is.
    fill: Option<WireFill>,
    /// How many new entries look like ones the journal has from elsewhere;
    /// `similar` lists them. `null` when `idMatches` is.
    similar: Option<usize>,
    /// Why a commit would be refused, such as a balance the journal gives that
    /// the new entries make wrong. `null` when it wouldn't be, or when
    /// `idMatches` is.
    refused: Option<String>,
    /// Everything the file holds, counted from its own lines, and what a
    /// commit would leave out of the books. `null` when `idMatches` is, or
    /// when the format's lines aren't counted.
    arrival: Option<Check>,
}

/// The entries a review covers; `import_sources_api::entries` lists them.
#[derive(Serialize)]
struct WireReviewCounts {
    all: usize,
    /// Those whose category is unknown.
    unknown: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireQbDateFormat {
    format: String,
    ambiguous: bool,
}

/// One parsed transaction, flattened for display — the same shape
/// `import_api::WireProposed` uses for a CSV candidate's sample.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireQbSample {
    id: String,
    date: String,
    description: String,
    postings: Vec<String>,
}

/// What matching this export's transactions against the journal by id found —
/// the QuickBooks-import analogue of `import_api::WireIdMatches`. No
/// `statusChanged` list: [`reimport::classify`] is always asked with
/// `status_mapped: false`, so it never answers
/// [`RowClassification::StatusOnly`] here. A QuickBooks export carries no
/// status at all, so a difference in one is folded into `conflicting`. For any
/// other source a mark is not compared: see [`classify`].
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbIdMatches {
    // `pub(crate)`: the CLI path (`import_api::cli_import_qb_journal`) reads
    // the three counts directly off a [`commit_journal`] result rather than
    // re-deriving them — see that function's own docs.
    pub(crate) new: usize,
    pub(crate) unchanged: usize,
    conflicting: Vec<WireQbConflict>,
    pub(crate) conflicting_total: usize,
}

/// One id the journal already holds differently.
///
/// Every string that is the user's own text (the id, the journal's
/// description, each side of a diff) goes through [`reported`], as the CSV
/// path's conflicts do.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireQbConflict {
    id: String,
    /// The journal transaction carrying this id (its tindex), so the client
    /// can show it whole or open it in the editor. Valid for the journal
    /// generation this answer was computed against only.
    index: u32,
    /// The journal copy's date and description: what a person recognises.
    date: String,
    description: String,
    /// Whether choosing "use the export's" would replace anything. `false`
    /// for an id more than one journal transaction carries, and for a
    /// difference only in the fields a replacement keeps (status, code,
    /// secondary date, header comment). See [`replacement_for`].
    updatable: bool,
    diffs: Vec<WireQbFieldDiff>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireQbFieldDiff {
    field: String,
    existing: String,
    incoming: String,
}

/// `POST /api/import/qb-journal/commit` — what was written.
///
/// `pub(crate)`: also the return type of [`commit_journal`], the extracted
/// write function `import_api::cli_import_qb_journal` calls directly (see its
/// own docs) rather than going through a `stageId` this process never stages.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbCommit {
    pub(crate) imported: usize,
    /// Conflicting ids replaced with the export's version. Always `0` unless
    /// the request set `updateChanged` or named ids in `updateIds`.
    pub(crate) updated: usize,
    /// Which ids those were, in export order.
    pub(crate) updated_ids: Vec<String>,
    pub(crate) id_matches: WireQbIdMatches,
    pub(crate) ordering: WireQbOrdering,
    /// How many review overrides the written transactions carry.
    pub(crate) overrides: usize,
    /// How many existing journal transactions `journalEdits` changed.
    pub(crate) journal_edited: usize,
    /// The accounts declared, and the ones whose declaration changed.
    pub(crate) declared: WireQbDeclared,
    /// Names the journal could not be given a tag for, so the next import asks
    /// about them again.
    not_remembered: Vec<String>,
    /// What was left out because it can't be read.
    #[serde(flatten)]
    problems: WireProblems,
    /// What was recorded of what the source says is reconciled.
    #[serde(flatten)]
    pub(crate) marks: WireMarks,
    /// What `fillDetails` added. `null` without it.
    pub(crate) filled: Option<WireFill>,
    /// How many new entries were ones the journal had already, so that nothing
    /// was added for them.
    same: usize,
    /// Each of those, beside the journal's own.
    left_out: Vec<WireSimilar>,
    /// Everything the file holds, looked for in the journal's files as they
    /// were saved. `null` when the format's lines aren't counted.
    pub(crate) arrival: Option<Check>,
    /// Why that couldn't be done, when the files can't be read again. The
    /// import is in them all the same.
    pub(crate) arrival_failed: Option<String>,
    /// What each account the export holds comes to now.
    balances: Vec<WireBalance>,
}

/// Whether the journal is still in date order after the import, and what a
/// re-sort would move — per **touched file**, since a multi-year import can
/// land rows in more than one, unlike the CSV path's single target.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbOrdering {
    pub(crate) in_order: bool,
    pub(crate) files: Vec<WireQbFileOrdering>,
    /// Transactions the `autoSortJournal` preference's re-sort already moved,
    /// across every touched file (0 when it is off or nothing was out of
    /// order).
    pub(crate) sorted: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbFileOrdering {
    /// A relative, forward-slash handle — the same shape `journals::targets`'
    /// ids take, and (when the file is one of the journal's own source files)
    /// usable straight away with the existing `POST /api/import/sort` route
    /// to fix it. See [`journal_handle`].
    pub(crate) journal_id: String,
    pub(crate) in_order: bool,
    moves: Vec<WireMove>,
}

/// The `commit` request body: just a stage handle. See the module docs for
/// why there is no `journalId`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireQbCommitRequest {
    stage_id: String,
    /// `rename` or `keep`. Absent means the journal's own default
    /// ([`qb_accounts::default_mode`]), as for the preview.
    #[serde(default)]
    mode: Option<String>,
    /// The journal account each of the export's names is. Written in the same
    /// save: a new account is declared, and a name the journal would not know
    /// again is remembered ([`source_names`]). A name left out is what the
    /// journal already says it is. Absent means no answers.
    #[serde(default)]
    mapping: BTreeMap<String, WireQbChoice>,
    /// Replace ids the journal holds differently with the export's version,
    /// instead of only reporting them. Absent means `false`.
    #[serde(default)]
    update_changed: bool,
    /// Replace only these conflicting ids with the export's version; every
    /// other conflict is reported and left alone. Exclusive with
    /// `updateChanged`. Absent means none.
    #[serde(default)]
    update_ids: Option<Vec<String>>,
    /// Review edits to the export's transactions, keyed by
    /// Trans #, applied after a fingerprint check. Absent means none.
    #[serde(default)]
    overrides: Vec<WireQbOverride>,
    /// Review edits to EXISTING journal transactions — the batch
    /// route's `edits` — written in the same edit and save.
    #[serde(default)]
    journal_edits: Vec<BatchEditIn>,
    /// Go ahead though it changes a period that is already reconciled. Without
    /// it such a commit is a `422` that says which, and writes nothing.
    #[serde(default)]
    into_reconciled: bool,
    /// What records that can't be read should have said. Absent means none.
    #[serde(default)]
    fixes: Vec<WireFix>,
    /// Also give the entries and accounts the journal holds already what they
    /// are missing of what the file says. Absent means `false`.
    #[serde(default)]
    fill_details: bool,
    /// Don't add these entries of the ones that `similar` lists: the journal's
    /// own get their ids. Any other is added.
    #[serde(default)]
    same: Vec<WireSame>,
}

/// What the user says one of the export's names is.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireQbChoice {
    /// Absent only in a preview, for a name whose kind is all that is settled.
    #[serde(default)]
    account: Option<String>,
    /// What it is, when that isn't what the preview took it for.
    #[serde(default)]
    kind: Option<SourceAccountKind>,
    /// The `type:` letter to declare a new account with, when that isn't what
    /// its kind and its name say.
    #[serde(default, rename = "type")]
    account_type: Option<String>,
}

/// A request's `mapping`, read.
#[derive(Debug, Default)]
pub(crate) struct Answers {
    pub(crate) mapping: BTreeMap<String, Choice>,
    /// Names given a kind and no account.
    pub(crate) kinds: BTreeMap<String, SourceAccountKind>,
}

impl Answers {
    /// The answers, when each one names its account.
    ///
    /// # Errors
    /// `400` naming one that doesn't.
    fn complete(self) -> Result<BTreeMap<String, Choice>, AppError> {
        match self.kinds.keys().next() {
            Some(name) => Err(AppError::BadRequest(format!(
                "say which account {:?} is",
                clip(name)
            ))),
            None => Ok(self.mapping),
        }
    }
}

/// A request's `mapping`, checked against the export it is for.
///
/// # Errors
/// `400` naming a name that isn't in the export, an account hledger would read
/// another way, or a type that isn't one.
pub(crate) fn answers_of(
    parsed: &QbJournal,
    journal: &Journal,
    mapping: &BTreeMap<String, WireQbChoice>,
) -> Result<Answers, AppError> {
    let mut answers = Answers::default();
    if mapping.is_empty() {
        return Ok(answers);
    }
    let exported = qb_accounts::export_accounts(parsed);
    let known: BTreeSet<&str> = exported
        .iter()
        .chain(parsed.sources.keys())
        .chain(parsed.earlier_names.values())
        .map(String::as_str)
        // The parents of a kept name are declared too.
        .flat_map(|name| {
            let above = name.match_indices(':').map(|(at, _)| &name[..at]);
            above.chain([name])
        })
        .collect();
    let misread = |name: &str| {
        let mut postings = parsed.transactions.iter().flat_map(|txn| &txn.postings);
        postings.any(|posting| posting.misread_as.as_deref() == Some(name))
    };
    for (name, choice) in mapping {
        if !known.contains(name.as_str()) && !misread(name) {
            return Err(AppError::BadRequest(format!(
                "{:?} is not a name in this {}",
                clip(name),
                import_api::export_noun(parsed.source)
            )));
        }
        let account_type = choice.account_type.as_deref().map(|letter| {
            qb_accounts::parse_type_letter(letter).ok_or_else(|| {
                AppError::BadRequest(format!(
                    "{:?} is not an account type: use one of A, L, E, R, X, C, V, G",
                    clip(letter)
                ))
            })
        });
        let account_type = account_type.transpose()?;
        let Some(account) = &choice.account else {
            let kind = choice.kind.ok_or_else(|| {
                AppError::BadRequest(format!("{:?} has neither account nor kind", clip(name)))
            })?;
            answers.kinds.insert(name.clone(), kind);
            continue;
        };
        let writable = qb_accounts::sanitize_name(account) == *account;
        if !writable && !ledgeline_core::accounts::is_declared(journal, account) {
            return Err(AppError::BadRequest(format!(
                "{:?} can't be written as an account name; {:?} can",
                clip(account),
                clip(&qb_accounts::sanitize_name(account))
            )));
        }
        answers.mapping.insert(
            name.clone(),
            Choice {
                account: account.clone(),
                kind: choice.kind,
                account_type,
            },
        );
    }
    Ok(answers)
}

/// What an import writes on accounts, and is told about names, before it
/// builds an entry.
#[derive(Debug, Default)]
pub(crate) struct Naming<'a> {
    pub(crate) mapping: BTreeMap<String, Choice>,
    /// Declarations settled by the caller.
    pub(crate) batch: DeclareBatch,
    /// QuickBooks accounts `batch` declares under their own names.
    pub(crate) declaring: Vec<String>,
    /// The Account List given with the export.
    pub(crate) list: Option<&'a AccountList>,
    /// Give what the journal holds already the details it is missing.
    pub(crate) fill: bool,
}

impl<'a> Naming<'a> {
    /// What the user answered, with the Account List given with the export.
    pub(crate) fn answered(
        mapping: BTreeMap<String, Choice>,
        list: Option<&'a StagedList>,
    ) -> Self {
        Self {
            declaring: mapping.keys().cloned().collect(),
            mapping,
            list: list.map(|list| list.list.as_ref()),
            ..Self::default()
        }
    }

    /// The answers for `parsed`'s names in `journal`.
    fn names<'j>(
        &self,
        journal: &'j Journal,
        parsed: &'j QbJournal,
        mode: NameMode,
    ) -> SourceNames<'j> {
        let chosen = self.mapping.iter();
        SourceNames::of(journal, parsed, mode).with_chosen(
            chosen
                .map(|(name, choice)| (name.clone(), choice.account.clone()))
                .collect(),
        )
    }

    /// Everything to write on `journal`'s accounts, and the names that can't
    /// be remembered.
    fn declarations(
        &self,
        journal: &Journal,
        parsed: &QbJournal,
        mode: NameMode,
    ) -> (DeclareBatch, Vec<String>) {
        let mut plan = source_names::plan(journal, parsed, self.list, mode, &self.mapping);
        let left = std::mem::take(&mut plan.not_remembered);
        let mut batch = self.batch.clone();
        if mode == NameMode::Keep && self.list.is_some() && batch.changes.is_empty() {
            // The list's tags for accounts declared already. Only a chosen
            // account can be refused, and there are none.
            batch.changes = crate::qb_accounts_api::keep_batch(journal, parsed, self.list, &[])
                .map_or_else(|_| Vec::new(), |tags| tags.changes);
        }
        if self.fill {
            // One in a file that isn't to be changed is left alone when it is
            // its turn.
            plan.changes
                .extend(self.missing(journal, parsed, mode, &|_| true));
        }
        (batch.with_names(plan), left)
    }

    /// What `journal`'s accounts are missing of what the export says of them.
    /// `writable` says whether an import may change a file of the journal.
    pub(crate) fn missing(
        &self,
        journal: &Journal,
        parsed: &QbJournal,
        mode: NameMode,
        writable: &dyn Fn(&std::path::Path) -> bool,
    ) -> Vec<AccountChange> {
        let mut missing = source_names::missing_details(journal, parsed, self.list, mode);
        missing.retain(|change| {
            let mut declared = journal.accounts.iter();
            let declared = declared.find(|decl| decl.name.0 == change.account);
            let first = declared.and_then(|decl| decl.directives().next());
            first.is_none_or(|directive| writable(&directive.source_file))
        });
        missing
    }
}

/// Which conflicting ids a commit replaces with the export's version.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum UpdateScope {
    /// Report every conflict, replace none: the default.
    #[default]
    None,
    /// Replace every conflict that can be replaced (`updateChanged`).
    All,
    /// Replace exactly these ids (`updateIds`): a per-row choice.
    Only(std::collections::BTreeSet<String>),
}

impl UpdateScope {
    /// The scope a commit request asks for.
    ///
    /// # Errors
    /// `400` when the request sets both `updateChanged` and `updateIds`: the
    /// two say different things, and guessing which was meant could replace
    /// a hand-edit the user chose to keep.
    fn from_request(update_changed: bool, update_ids: Option<&[String]>) -> Result<Self, AppError> {
        match (update_changed, update_ids) {
            (true, Some(_)) => Err(AppError::BadRequest(
                "send either updateChanged or updateIds, not both".to_string(),
            )),
            (true, None) => Ok(Self::All),
            (false, Some(ids)) if !ids.is_empty() => Ok(Self::Only(ids.iter().cloned().collect())),
            (false, _) => Ok(Self::None),
        }
    }

    /// The command line's `--update-changed`: every conflict, or none.
    pub(crate) fn all_if(update_changed: bool) -> Self {
        if update_changed {
            Self::All
        } else {
            Self::None
        }
    }

    /// Whether this scope replaces `id`, given that it conflicts.
    fn covers(&self, id: &str) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Only(ids) => ids.contains(id),
        }
    }

    /// Whether `row` is written by a commit under this scope: every new
    /// transaction, and each conflicting one the scope covers.
    pub(crate) fn writes(&self, row: &Classified) -> bool {
        match row.classification {
            RowClassification::New => true,
            RowClassification::Conflicting { .. } => self.covers(&row.id),
            RowClassification::Unchanged | RowClassification::StatusOnly { .. } => false,
        }
    }

    /// Refuse an `Only` scope naming an id this commit cannot replace.
    ///
    /// # Errors
    /// `400` for an id not in the export; `409` for one in the export that
    /// the journal no longer holds differently, since that means the journal
    /// changed after the preview the choice was made on.
    fn check(&self, built: &[Classified], source: ImportSource) -> Result<(), AppError> {
        let Self::Only(ids) = self else {
            return Ok(());
        };
        let label = source.label();
        for id in ids {
            let Some(row) = built.iter().find(|row| row.id == *id) else {
                return Err(AppError::BadRequest(format!(
                    "{label} transaction {:?} is not in this export",
                    clip(id)
                )));
            };
            if !matches!(row.classification, RowClassification::Conflicting { .. }) {
                return Err(AppError::Conflict(format!(
                    "{label} transaction {} no longer differs from the journal; preview the \
                     import again",
                    row.id
                )));
            }
        }
        Ok(())
    }
}

/// What the person decided about a QuickBooks commit. The command line has no
/// review step, so there it is only `into_reconciled`.
#[derive(Default)]
pub(crate) struct QbReview<'a> {
    pub(crate) overrides: &'a [WireQbOverride],
    pub(crate) journal_edits: &'a [BatchEditIn],
    /// It may change a period that is already reconciled.
    pub(crate) into_reconciled: bool,
    /// Which new entries are ones the journal has already.
    pub(crate) same: &'a [WireSame],
}

// ===========================================================================
// Handlers
// ===========================================================================

/// `GET /api/import/qb-journal/{stageId}`.
pub(crate) async fn preview(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    Query(query): Query<PreviewQuery>,
) -> Result<Response, AppError> {
    let Json(body) = crate::reports_api::compute(move || {
        let mode = parse_mode(query.mode.as_deref())?;
        run_preview(&state, &stage_id, mode)
    })
    .await?;
    Ok(no_store(body))
}

/// `GET /api/import/qb-journal/{stageId}`'s query: which mode to preview in.
/// Absent means the mode the journal suggests ([`qb_accounts::default_mode`]).
#[derive(Deserialize)]
pub(crate) struct PreviewQuery {
    mode: Option<String>,
}

/// A request's `mode`, read: `rename`, `keep`, or absent.
///
/// # Errors
/// `400` for anything else.
pub(crate) fn parse_mode(raw: Option<&str>) -> Result<Option<NameMode>, AppError> {
    raw.map(|raw| {
        NameMode::parse(raw).ok_or_else(|| {
            AppError::BadRequest(format!(
                "mode must be \"rename\" or \"keep\", not {:?}",
                clip(raw)
            ))
        })
    })
    .transpose()
}

/// The mode an import of `parsed` runs in: the one asked for, else the
/// journal's own default. Keep is QuickBooks-only.
///
/// # Errors
/// `400` for keep on any other source.
pub(crate) fn mode_for(
    parsed: &QbJournal,
    journal: &Journal,
    requested: Option<NameMode>,
) -> Result<NameMode, AppError> {
    match requested {
        Some(NameMode::Keep) if parsed.source != ImportSource::QuickBooks => {
            Err(AppError::BadRequest(format!(
                "a {} keeps no account names of its own; map its accounts instead",
                import_api::export_noun(parsed.source)
            )))
        }
        Some(mode) => Ok(mode),
        None => Ok(qb_accounts::default_mode(parsed, journal)),
    }
}

fn run_preview(
    state: &AppState,
    stage_id: &str,
    mode: Option<NameMode>,
) -> Result<WireQbPreview, AppError> {
    let ask = PreviewAsk {
        mode,
        ..PreviewAsk::default()
    };
    run_preview_with(state, stage_id, &ask)
}

/// What a preview is asked for.
#[derive(Default)]
pub(crate) struct PreviewAsk {
    pub(crate) mode: Option<NameMode>,
    /// The user's answers so far.
    pub(crate) mapping: BTreeMap<String, WireQbChoice>,
    pub(crate) fixes: Vec<WireFix>,
    /// Take each suggestion the user hasn't answered as the answer, to say
    /// what an import would do now.
    pub(crate) suggested: bool,
}

/// The preview as it is with the user's answers so far.
pub(crate) fn run_preview_with(
    state: &AppState,
    stage_id: &str,
    ask: &PreviewAsk,
) -> Result<WireQbPreview, AppError> {
    let (id, stage) = resolve_stage(state, stage_id)?;
    let (parsed, ids) = stage.journal_with(&ask.fixes, &state.snapshot().raw)?;
    let answers = answers_of(&parsed, &state.snapshot().raw, &ask.mapping)?;
    preview_of(state, id, &stage, &parsed, &ids, ask, answers)
}

/// `POST /api/import/qb-journal/commit`.
pub(crate) async fn commit(
    State(state): State<AppState>,
    payload: Result<Json<WireQbCommitRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    // Serialize against CSV imports too: both can touch the same journal
    // file.
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = crate::reports_api::compute(move || run_commit(&state, &request)).await?;
    Ok(no_store(body))
}

// ===========================================================================
// Resolving a stage
// ===========================================================================

pub(crate) fn resolve_stage(
    state: &AppState,
    raw: &str,
) -> Result<(String, Arc<QbStage>), AppError> {
    let id = StageId::parse(raw).ok_or_else(|| stage_not_found(raw))?;
    let stage = state
        .qb_stages()
        .get(&id)
        .ok_or_else(|| stage_not_found(raw))?;
    Ok((id.as_str().to_string(), stage))
}

fn stage_not_found(raw: &str) -> AppError {
    let clipped: String = raw.chars().take(120).collect();
    AppError::NotFound(format!(
        "{clipped:?} is not a staged QuickBooks Journal or QIF upload this server is holding; \
         drop the file again"
    ))
}

// ===========================================================================
// Preview: classify against the journal as it stands, report
// ===========================================================================

fn preview_of(
    state: &AppState,
    stage_id: String,
    stage: &QbStage,
    held: &Arc<QbJournal>,
    ids: &ProblemIds,
    ask: &PreviewAsk,
    answers: Answers,
) -> Result<WireQbPreview, AppError> {
    let snapshot = state.snapshot();
    // As written: a posting a rule or lot tracking adds is not in the file,
    // so an entry already imported would look changed.
    let journal = &snapshot.raw;
    let original: &QbJournal = held;
    let list = stage.account_list();
    let list = list.as_ref();
    let mode = mode_for(original, journal, ask.mode)?;
    let index = reimport::build_index(journal, reimport::ID_TAG);
    let Answers { mapping, kinds } = answers;
    let naming = Naming::answered(mapping, list);
    let names = naming.names(journal, original, mode);
    let known = sources::Known {
        names: &names,
        mapping: &naming.mapping,
        kinds: &kinds,
    };
    let sources = sources::uses(original, journal, &known);

    let parsed = &*qb_import::under_earlier_names(original, |name| names.resolve(name), &index);
    let redactor = Redactor::for_journal(journal);
    let mut taken = BTreeMap::new();
    let (mut unmapped, suggested_accounts, keep, list_types) = match mode {
        NameMode::Rename => {
            let unmapped =
                qb_import::unmapped_accounts(|name| names.resolve(name), &parsed.transactions);
            let types = AccountTypes::new(&account_decls(journal));
            let suggested = qb_import::suggest_accounts(
                parsed,
                &unmapped,
                &sources::journal_accounts(journal),
                &types,
            );
            let list_types = list.map_or_else(Default::default, |list| {
                crate::qb_accounts_api::list_types(&unmapped, &list.list)
            });
            if ask.suggested {
                let open = sources.iter().filter(|used| used.answered_by.is_none());
                taken.extend(open.filter_map(|used| {
                    let account = used.account.clone()?;
                    let choice = Choice {
                        account,
                        kind: kinds.get(used.name).copied(),
                        account_type: None,
                    };
                    Some((used.name.to_string(), choice))
                }));
            }
            (unmapped, suggested, None, list_types)
        }
        NameMode::Keep => {
            let mut plan =
                qb_accounts::keep_plan(parsed, journal, list.map(|list| list.list.as_ref()));
            let keep = crate::qb_accounts_api::wire_keep(journal, &plan);
            plan.pending
                .retain(|account| !naming.declaring.contains(&account.source));
            let unmapped = plan
                .pending
                .iter()
                .map(|account| account.source.clone())
                .collect();
            if ask.suggested {
                taken.extend(plan.pending.into_iter().filter_map(|account| {
                    let (letter, _) = account.suggested?;
                    let choice = Choice {
                        account: account.name,
                        kind: None,
                        account_type: Some(letter),
                    };
                    Some((account.source, choice))
                }));
            }
            (unmapped, Default::default(), Some(keep), Default::default())
        }
    };

    // From here on, as if every suggestion taken were an answer.
    let naming = if taken.is_empty() {
        naming
    } else {
        let mut mapping = naming.mapping.clone();
        mapping.extend(taken);
        Naming::answered(mapping, list)
    };
    let names = naming.names(journal, original, mode);
    let parsed = &*qb_import::under_earlier_names(original, |name| names.resolve(name), &index);
    if ask.suggested {
        match mode {
            NameMode::Rename => {
                unmapped =
                    qb_import::unmapped_accounts(|name| names.resolve(name), &parsed.transactions);
            }
            NameMode::Keep => unmapped.retain(|name| !naming.declaring.contains(name)),
        }
    }
    let account_list = list.map(|list| crate::qb_accounts_api::wire_list(parsed, list));
    let sources = sources
        .into_iter()
        .map(|used| crate::import_sources_api::wire_source(used, original, journal, &redactor))
        .collect();

    let (id_matches, review, marks, fill, similar, refused, arrival) = if unmapped.is_empty() {
        let (declaring, _) = naming.declarations(journal, original, mode);
        let mut built = build_and_classify(journal, &index, &names, parsed, &declaring.declare)?;
        let known =
            import_transfers::join(parsed, |name| names.resolve(name), &snapshot, &mut built);
        let similar = import_similar::find(&snapshot, original.source, &built, &known);
        import_similar::mark_all(journal, &mut built, &similar);
        let built = built;
        let marks = Some(Marks::of(original, parsed, |name| names.resolve(name)));
        let refused = state.editing_enabled().then(|| {
            // A question is asked when it comes to it.
            let writes = Writes {
                parsed: original,
                built: &built,
                scope: &UpdateScope::None,
                naming: &naming,
                marks: marks.as_ref(),
                mode,
            };
            writes.check(state, true).err()
        });
        let refused = refused
            .flatten()
            .map(|error| redactor.apply(&error.to_string()));
        let writable = import_marks::in_folder(&snapshot);
        let accounts = naming.missing(journal, original, mode, &writable);
        let (fill, _) = preview_fill(
            &snapshot,
            &index,
            &built,
            &UpdateScope::None,
            marks.as_ref(),
            &accounts,
        )?;
        let marks = preview_marks(
            &snapshot,
            &index,
            &built,
            &UpdateScope::None,
            false,
            marks.as_ref(),
        )?;
        let classes = snapshot.classes();
        let unknown = built
            .iter()
            .filter(|row| is_unknown(&row.transaction, &classes))
            .count();
        let review = WireReviewCounts {
            all: built.len(),
            unknown,
        };
        let arrival = stage.arrival(held, &snapshot, &built, |name| names.resolve(name))?;
        (
            Some(wire_id_matches(&index, &built, &redactor)),
            Some(review),
            marks,
            Some(fill),
            Some(similar.len()),
            refused,
            arrival.map(|check| import_arrival::wire(check, &redactor)),
        )
    } else {
        (None, None, WireMarks::default(), None, None, None, None)
    };

    let posting_count = parsed
        .transactions
        .iter()
        .map(|txn| txn.postings.len())
        .sum();
    let sample = parsed
        .transactions
        .iter()
        .take(SAMPLE_TRANSACTIONS)
        .map(wire_sample)
        .collect();

    Ok(WireQbPreview {
        stage_id,
        mode: mode.as_str(),
        default_mode: qb_accounts::default_mode(parsed, journal).as_str(),
        can_keep: parsed.source == ImportSource::QuickBooks,
        account_list,
        keep,
        list_types,
        source: parsed.source.stage_format(),
        source_label: parsed.source.label(),
        transaction_count: parsed.transactions.len(),
        posting_count,
        date_format: WireQbDateFormat {
            format: parsed.date_format.format.clone(),
            ambiguous: parsed.date_format.ambiguous,
        },
        unmapped_accounts: unmapped,
        suggested_accounts,
        sample,
        sources,
        id_matches,
        review,
        problems: WireProblems::of(parsed, ids, &redactor),
        marks,
        fill,
        similar,
        refused,
        arrival,
    })
}

/// What a commit works out to write.
struct Writes<'a> {
    parsed: &'a QbJournal,
    built: &'a [Classified],
    scope: &'a UpdateScope,
    naming: &'a Naming<'a>,
    marks: Option<&'a Marks>,
    mode: NameMode,
}

impl Writes<'_> {
    /// For the journal `editor` holds, with no balance check for the accounts
    /// in `refused`. Also what it does to the reconciled marks, and the names it
    /// can't remember.
    fn plan(
        &self,
        editor: &ledgeline_core::edit::JournalEditor,
        refused: &std::collections::BTreeSet<String>,
    ) -> Result<(edit_api::ImportWrite, PlannedMarks, Vec<String>), AppError> {
        let index = reimport::build_index(editor.journal(), reimport::ID_TAG);
        let (write, planned) = import_marks::plan(
            editor.journal(),
            &index,
            self.built,
            self.scope,
            self.naming.fill,
            self.marks,
            &import_marks::editable_in(editor),
            refused,
        )?;
        let (declarations, left) =
            self.naming
                .declarations(editor.journal(), self.parsed, self.mode);
        let write = edit_api::ImportWrite {
            declarations,
            ..write
        };
        Ok((write, planned, left))
    }

    /// Refuse what the commit would refuse, writing nothing.
    fn check(&self, state: &AppState, into_reconciled: bool) -> Result<(), AppError> {
        edit_api::try_import(
            state,
            into_reconciled,
            InsertPosition::DateOrdered,
            &mut |editor, refused| self.plan(editor, refused).map(|(write, ..)| write),
        )
    }
}

/// What filling in would add to the entries of `built` that the journal holds
/// and `scope` doesn't replace, and to its `accounts`, and the ids of those that
/// then say everything their file does. What is recorded as reconciled is that of
/// the whole import: a new entry can move the day an account is reconciled
/// through. Nothing here is written.
fn preview_fill(
    snapshot: &crate::Snapshot,
    index: &reimport::IdIndex<'_>,
    built: &[Classified],
    scope: &UpdateScope,
    marks: Option<&Marks>,
    accounts: &[AccountChange],
) -> Result<(WireFill, HashSet<String>), AppError> {
    let (_, planned) = import_marks::plan(
        &snapshot.raw,
        index,
        built,
        scope,
        true,
        marks,
        &import_marks::editable_from(snapshot),
        &BTreeSet::new(),
    )?;
    let redactor = Redactor::for_journal(&snapshot.raw);
    let whole = planned.found.iter();
    let whole = whole.filter(|entry| entry.is_filled() && entry.missing.kept.is_empty());
    let whole = whole.flat_map(|entry| entry.ids.clone()).collect();
    let fill = WireFill {
        counts: details::Counts::of(&planned.found),
        accounts: accounts.len(),
        marked: planned.recorded_held(),
        marks: import_marks::report(marks, &snapshot.raw, &planned, &redactor),
    };
    Ok((fill, whole))
}

/// What a commit under `scope` would record of what the source says is
/// reconciled. Nothing here is written.
fn preview_marks(
    snapshot: &crate::Snapshot,
    index: &reimport::IdIndex<'_>,
    built: &[Classified],
    scope: &UpdateScope,
    fill: bool,
    marks: Option<&Marks>,
) -> Result<WireMarks, AppError> {
    if marks.is_none() && matches!(scope, UpdateScope::None) {
        return Ok(WireMarks::default());
    }
    let (_, planned) = import_marks::plan(
        &snapshot.raw,
        index,
        built,
        scope,
        fill,
        marks,
        &import_marks::editable_from(snapshot),
        &std::collections::BTreeSet::new(),
    )?;
    let redactor = Redactor::for_journal(&snapshot.raw);
    Ok(import_marks::report(
        marks,
        &snapshot.raw,
        &planned,
        &redactor,
    ))
}

/// A classification as the review rows spell it.
pub(crate) fn classification_word(classification: &RowClassification) -> &'static str {
    match classification {
        RowClassification::New => "new",
        RowClassification::Unchanged => "unchanged",
        // Never produced here (see `WireQbIdMatches`), and a difference is a
        // difference.
        RowClassification::StatusOnly { .. } | RowClassification::Conflicting { .. } => "changed",
    }
}

/// Every built transaction rendered exactly as the editor will write it, held
/// as one staged text — so a fingerprint is of the text a
/// transaction would be written as, and the preview and the commit, which
/// build the same transactions, agree on it.
pub(crate) fn staged_text<'a>(
    built: impl IntoIterator<Item = &'a Classified>,
) -> Result<StagedText, AppError> {
    let text = built
        .into_iter()
        .map(|row| ledgeline_core::format_transaction(&row.transaction))
        .collect::<Vec<_>>()
        .join("\n");
    StagedText::parse(&text).map_err(AppError::from)
}

/// Apply a commit's review overrides to the transactions it is
/// about to write. Each must name a Trans # this commit WRITES — a new one, or
/// a changed one the [`UpdateScope`] covers — and echo the fingerprint the preview
/// gave it; the edited transaction then replaces the built one.
///
/// # Errors
/// `400` for an id not in the export, or not written by this commit; `409`
/// naming the id whose fingerprint is stale; `400` for a refused op.
fn apply_overrides(
    styles: &Journal,
    built: &mut [Classified],
    overrides: &[WireQbOverride],
    scope: &UpdateScope,
    source: ImportSource,
) -> Result<(), AppError> {
    if overrides.is_empty() {
        return Ok(());
    }
    let label = source.label();
    crate::import_review::check_override_count(overrides.len())?;
    let mut staged = staged_text(&*built)?;
    let edits = overrides
        .iter()
        .map(|override_| {
            let position = built
                .iter()
                .position(|row| row.id == override_.id)
                .ok_or_else(|| {
                    AppError::BadRequest(format!(
                        "{label} transaction {:?} is not in this export",
                        clip(&override_.id)
                    ))
                })?;
            let row = &built[position];
            if !scope.writes(row) {
                return Err(AppError::BadRequest(format!(
                    "{label} transaction {} is not written by this commit, so it cannot carry a \
                     review edit",
                    row.id
                )));
            }
            Ok(StagedEdit {
                position,
                fingerprint: &override_.fingerprint,
                ops: &override_.ops,
                label: format!(
                    "{label} transaction {} ({} {})",
                    row.id, row.transaction.date, row.transaction.description
                ),
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    staged.apply(&edits, styles)?;
    for edit in &edits {
        let mut edited = staged.current().transactions[edit.position].clone();
        // The editor reassigns the index and the place on write, exactly as
        // for a built transaction.
        edited.index = Tindex(0);
        edited.source_span = (
            SourcePos { line: 1, column: 1 },
            SourcePos { line: 1, column: 1 },
        );
        edited.source_file = PathBuf::new();
        let row = &mut built[edit.position];
        row.flags = import_marks::carried_flags(
            &row.transaction.postings,
            &row.flags,
            &edited.postings,
            true,
        );
        row.transaction = edited;
    }
    Ok(())
}

/// A client's string, bounded for an error body.
pub(crate) fn clip(value: &str) -> String {
    value.chars().take(120).collect()
}

/// The longest user string a conflict carries: the bound the CSV path's
/// conflicts use too.
const MAX_FIELD_CHARS: usize = 128;

/// A journal's or an export's own text, made safe for a response body the
/// way the CSV path's conflicts are: any path this server knows rewritten to
/// its handle, then bounded, with a visible `…` when clipped.
pub(crate) fn reported(redactor: &Redactor, value: &str) -> String {
    let redacted = redactor.apply(value);
    let mut clipped: String = redacted.chars().take(MAX_FIELD_CHARS).collect();
    if clipped.len() < redacted.len() {
        clipped.push('\u{2026}');
    }
    clipped
}

fn wire_sample(txn: &QbTransaction) -> WireQbSample {
    WireQbSample {
        id: txn.id.clone(),
        date: txn.date.clone(),
        description: qb_import::description_for(txn),
        postings: txn
            .postings
            .iter()
            // Rendered plainly — no commodity, no style: a display string for a
            // person, not a value going into the journal (that path infers a
            // proper `AmountStyle`; see [`build_posting`]). Exact string
            // arithmetic, never a float, through the editor's own renderer: it
            // clamps `places` to `MAX_RENDER_PLACES`, which this module's private
            // copy of it did not.
            .map(|posting| {
                let money = ledgeline_core::edit::render_dec(posting.amount, '.');
                match &posting.units {
                    // Shares of a security, then what they're worth.
                    Some(units) => format!(
                        "{}  {} {} ({money})",
                        posting.account,
                        ledgeline_core::edit::render_dec(units.quantity, '.'),
                        units.commodity
                    ),
                    None => format!("{}  {money}", posting.account),
                }
            })
            .collect(),
    }
}

/// One classified transaction: its QuickBooks id, the [`Transaction`] built
/// from it (every account already resolved), and what [`reimport::classify`]
/// made of it against the journal as it stands.
#[derive(Debug, Clone)]
pub(crate) struct Classified {
    pub(crate) id: String,
    pub(crate) transaction: Transaction,
    pub(crate) classification: RowClassification,
    /// For each posting, whether the source says it is reconciled; `None` when
    /// the source never says.
    pub(crate) flags: Vec<Option<bool>>,
    /// The posting that earlier versions wrote the entry's own note on.
    pub(crate) noted: Option<usize>,
    /// The journal's entry that this new one is, as the user said: it is known
    /// by this id from then on, and nothing is added.
    pub(crate) same: Option<SameAs>,
    /// How it goes with the other side of its transfer, which the journal has.
    pub(crate) join: Option<Join>,
    /// The line of the journal's entry that it is, when that entry is more than
    /// this one or is found by another id.
    pub(crate) part_of: Option<PartOf>,
    /// What can be the other side, though nothing shows that it is.
    pub(crate) maybe: Vec<Maybe>,
    /// What it is of, when it has a line for another account with a register.
    pub(crate) around: Option<Around>,
    /// The journal has a transfer in it as another entry, and its own has no line
    /// for that.
    pub(crate) is_apart: bool,
    /// What of it is reconciled on a line of another entry of the journal's.
    pub(crate) reconciled_in: Vec<(Tindex, Posting)>,
}

impl Classified {
    /// Whether an import adds it.
    pub(crate) fn is_added(&self) -> bool {
        self.classification == RowClassification::New && self.same.is_none()
    }
}

/// Build every transaction and classify it by id, in export order.
///
/// # Preconditions
/// Every posting account in `transactions` must resolve against `names`, i.e.
/// [`qb_import::unmapped_accounts`] over the same two arguments must be
/// empty. Callers check that first (see [`preview_of`]/[`run_commit`]) because
/// there is nothing safe to build otherwise; asking this function to guess an
/// account would be exactly the "guess or default" this pipeline was built to
/// refuse.
///
/// `declaring` is about to be declared in the same save, and is read as if it
/// were already.
fn build_and_classify(
    journal: &Journal,
    index: &reimport::IdIndex<'_>,
    names: &SourceNames<'_>,
    parsed: &QbJournal,
    declaring: &[qb_accounts::NewDeclaration],
) -> Result<Vec<Classified>, AppError> {
    let commodity = commodity_for(journal);
    let customer_lines = CustomerLines::new(journal, declaring);
    let build = |qb_txn: &QbTransaction, transfers: &[(usize, String)]| {
        build_transaction(
            journal,
            qb_txn,
            parsed.source,
            names,
            &commodity,
            &customer_lines,
            transfers,
        )
    };
    let own_ids: HashSet<&str> = parsed.transactions.iter().map(|txn| &*txn.id).collect();
    parsed
        .transactions
        .iter()
        .map(|qb_txn| {
            let origin = parsed.registers.origins.get(&qb_txn.id);
            let transfers = origin.map_or(&[][..], |origin| &origin.others);
            let Built {
                transaction,
                reconciled,
                noted,
            } = build(qb_txn, transfers)?;
            let transaction = with_other_ids(transaction, qb_txn, origin);
            let mut classification = classify(index, &qb_txn.id, &transaction, parsed.source);
            // Lines of one account are kept apart by marks and notes that
            // earlier versions didn't read, and for each transfer to have its
            // own. Those wrote them as one line.
            if matches!(classification, RowClassification::Conflicting { .. }) {
                let earlier = as_earlier_versions_read(qb_txn);
                let whole = (!transfers.is_empty()).then(|| qb_txn.clone());
                for earlier in whole.into_iter().chain(earlier) {
                    let earlier = build(&earlier, &[])?.transaction;
                    let read = classify(index, &qb_txn.id, &earlier, parsed.source);
                    if read == RowClassification::Unchanged {
                        classification = read;
                        break;
                    }
                }
            }
            let mut flags: Vec<Option<bool>> = reconciled
                .into_iter()
                .map(|flag| parsed.source.marks_reconciled().then_some(flag))
                .collect();
            let mut reconciled_in = Vec::new();
            for (leg, other) in copies_apart(index, &own_ids, qb_txn, origin) {
                let QbPosting {
                    account, amount, ..
                } = &qb_txn.postings[*leg];
                let account = names.resolve(account);
                let mut lines = transaction.postings.iter().zip(&mut flags);
                let line = lines.find(|(line, flag)| {
                    **flag == Some(true)
                        && Some(&line.account.0) == account.as_ref()
                        && line.amounts.iter().all(|a| a.quantity == *amount)
                });
                if let Some((line, flag)) = line {
                    *flag = None;
                    reconciled_in.push((other, line.clone()));
                }
            }
            Ok(Classified {
                id: qb_txn.id.clone(),
                transaction,
                classification,
                noted,
                same: None,
                join: None,
                part_of: None,
                maybe: Vec::new(),
                around: None,
                is_apart: false,
                reconciled_in,
                flags,
            })
        })
        .collect()
}

/// `reimport::classify`, for an entry of `source`.
///
/// `status_mapped` is always `false`: a clearing mark is never synced from an
/// export. Nor, except for QuickBooks, whose export has none, is it compared.
/// The user marks entries as they reconcile, and what these exports say about
/// the two sides of a transfer goes on its lines, so a difference in marks says
/// nothing about the entry having changed.
fn classify(
    index: &reimport::IdIndex<'_>,
    id: &str,
    transaction: &Transaction,
    source: ImportSource,
) -> RowClassification {
    match reimport::classify(index, id, transaction, false) {
        RowClassification::Conflicting { index, mut diffs }
            if source != ImportSource::QuickBooks =>
        {
            diffs.retain(|diff| diff.field != "status");
            if diffs.is_empty() {
                RowClassification::Unchanged
            } else {
                RowClassification::Conflicting { index, diffs }
            }
        }
        other => other,
    }
}

/// The lines of `qb_txn` that are a copy of a transfer which the journal has as an entry
/// of its own beside it, each with that entry. What the file says of such a copy is
/// that entry's: a statement has the money once. `own_ids` are those of the file's
/// entries, so one of theirs is no copy's.
fn copies_apart<'a>(
    index: &reimport::IdIndex<'_>,
    own_ids: &HashSet<&str>,
    qb_txn: &QbTransaction,
    origin: Option<&'a ledgeline_core::qb_journal::Origin>,
) -> impl Iterator<Item = (&'a usize, Tindex)> {
    let own = index.get(&qb_txn.id).map(|(entry, _)| entry);
    let copies = origin.map_or(&[][..], |origin| &origin.copies).iter();
    copies.filter_map(move |(leg, id)| {
        let is_in_it = reimport::ids_of(own?, reimport::ID_TAG).contains(&id.as_str());
        let (other, _) = index.get(id)?;
        (!is_in_it && !own_ids.contains(id.as_str())).then_some((leg, other.index))
    })
}

/// `built`, made of `qb_txn`, with the id of each copy that has another date: nothing
/// else would show that the entry is that one too.
fn with_other_ids(
    built: Transaction,
    qb_txn: &QbTransaction,
    origin: Option<&ledgeline_core::qb_journal::Origin>,
) -> Transaction {
    let copies = origin.map_or(&[][..], |origin| &origin.copies).iter();
    let dated = copies.filter(|(leg, _)| qb_txn.postings[*leg].date.is_some());
    dated.fold(built, |mut entry, (_, id)| {
        entry.comment = import_transfers::with_id(&entry.comment, id);
        entry.tags.push((reimport::ID_TAG.to_string(), id.clone()));
        entry
    })
}

/// `qb_txn` with only what earlier versions read of it, or `None` when that
/// is all there is.
fn as_earlier_versions_read(qb_txn: &QbTransaction) -> Option<QbTransaction> {
    let read_more = |posting: &QbPosting| {
        posting.status.is_some()
            || posting.reconciled
            || posting.notes_on_entry
            || !posting.more_notes.is_empty()
            || !posting.more_classes.is_empty()
            || posting.date.is_some()
    };
    qb_txn.postings.iter().any(read_more).then(|| {
        let postings = qb_txn.postings.iter().cloned();
        QbTransaction {
            postings: postings
                .map(|posting| {
                    // Several classes were read as one: `A:B`.
                    let classes = posting.class.into_iter().chain(posting.more_classes);
                    let classes: Vec<String> = classes.collect();
                    QbPosting {
                        class: (!classes.is_empty()).then(|| classes.join(":")),
                        more_classes: Vec::new(),
                        more_notes: Vec::new(),
                        notes_on_entry: false,
                        status: None,
                        reconciled: false,
                        date: None,
                        ..posting
                    }
                })
                .collect(),
            ..qb_txn.clone()
        }
    })
}

fn wire_id_matches(
    index: &reimport::IdIndex<'_>,
    built: &[Classified],
    redactor: &Redactor,
) -> WireQbIdMatches {
    let mut new = 0;
    let mut unchanged = 0;
    let mut conflicting = Vec::new();
    for row in built {
        match &row.classification {
            RowClassification::New => new += 1,
            RowClassification::Unchanged => unchanged += 1,
            // `status_mapped` is always `false`, so this never occurs (see
            // `WireQbIdMatches`'s docs) — matched anyway,
            // exhaustively, rather than behind a wildcard that would hide a
            // change to `classify`'s status-mapping rule.
            RowClassification::StatusOnly { .. } => {}
            RowClassification::Conflicting {
                index: existing,
                diffs,
            } => {
                let held = index.get(&row.id).map(|(txn, _)| txn);
                conflicting.push(WireQbConflict {
                    id: reported(redactor, &row.id),
                    index: existing.0,
                    date: held.map(|txn| txn.date.clone()).unwrap_or_default(),
                    description: held
                        .map(|txn| reported(redactor, &txn.description))
                        .unwrap_or_default(),
                    updatable: replacement_for(index, row).is_some(),
                    diffs: diffs
                        .iter()
                        .map(|diff| WireQbFieldDiff {
                            // Our own phrase, not the user's own text.
                            field: diff.field.clone(),
                            existing: reported(redactor, &diff.existing),
                            incoming: reported(redactor, &diff.incoming),
                        })
                        .collect(),
                });
            }
        }
    }
    let conflicting_total = conflicting.len();
    WireQbIdMatches {
        new,
        unchanged,
        conflicting,
        conflicting_total,
    }
}

// ===========================================================================
// Building a `core::Transaction` from one `QbTransaction`
// ===========================================================================

/// The commodity every posting [`build_posting`] writes, since a QuickBooks
/// export carries no currency information of its own at all — every amount is
/// a bare number.
///
/// Preferred in order:
/// 1. The journal's own declared default (a `D AMOUNT` directive —
///    [`Journal::default_commodity`]).
/// 2. The commodity used most often across the journal's own posting amounts
///    already. Something other than a currency that has a cost or a lot, at
///    least as often as it is spent or held as money, is an investment. It is
///    never the answer, and counts as what it cost: a brokerage's file has more
///    lines of shares than of money. First-seen order breaking a tie (the same
///    "first occurrence" precedent [`Journal::commodity_styles`]'s own docs name).
/// 3. The journal's ONE declared [`Journal::commodity_styles`] entry, if it
///    has exactly one — found necessary against a real, freshly-split
///    multi-file journal: a `commodity $1,000.00` line (hledger's DISPLAY-
///    STYLE directive — decimal places, symbol position — distinct from `D`,
///    which is the only thing step 1 reads) with no transactions anywhere
///    yet for step 2 to learn from is exactly "a journal that states, in the
///    author's own words, which commodity it is denominated in" without a
///    `D` line or existing data — the same class of signal `default_commodity`
///    exists to capture, just spelled with the OTHER directive. Two or more
///    declared commodities is genuine ambiguity, so this step declines rather
///    than guessing between them.
/// 4. No commodity at all — a journal with no default, no amount anywhere to
///    learn from, and no (or an ambiguous) declared style — which is the best
///    any answer can be there.
///
/// **Not** `default_commodity` alone. Most real journals write `$100.00`
/// throughout and never declare a `D` line (the scratch journal
/// `qb_journal_endpoints.rs` tests against is exactly this shape), so falling
/// back to an empty commodity on `None` would write every QuickBooks-imported
/// amount with NO commodity symbol — silently a different journal style than
/// the rest of the file, and exactly the "blank commodity" failure mode
/// `edit_api`'s balance-assertion check already refuses for the same reason:
/// it does not round-trip to the amount that was meant.
pub(crate) fn commodity_for(journal: &Journal) -> Commodity {
    if let Some(commodity) = &journal.default_commodity {
        return commodity.clone();
    }
    let amounts = || {
        let postings = journal.transactions.iter().flat_map(|txn| &txn.postings);
        postings.flat_map(|posting| &posting.amounts)
    };
    let declared = declared_types(&account_decls_from(&journal.accounts));
    let currencies = Currencies::from_declared(&journal.transactions, &declared)
        .with_currency_tags(&journal.commodity_tags);
    // Euros bought with dollars are still money.
    let is_unit =
        |amount: &Amount| amount.is_annotated() && !currencies.is_currency(&amount.commodity.0);
    let types = AccountTypes::from_declared(declared);
    let is_spent = |posting: &Posting| {
        types.is_cash(&posting.account.0) || types.is_type(&posting.account.0, AccountType::Expense)
    };
    // How often each has a cost, and how often it is used as money.
    let mut uses: HashMap<&Commodity, (usize, usize)> = HashMap::new();
    for posting in journal.transactions.iter().flat_map(|txn| &txn.postings) {
        for amount in &posting.amounts {
            if is_unit(amount) {
                uses.entry(&amount.commodity).or_default().0 += 1;
                uses.entry(&paid_in(amount).commodity).or_default().1 += 1;
            } else if is_spent(posting) {
                uses.entry(&amount.commodity).or_default().1 += 1;
            }
        }
    }
    let uses = uses.into_iter();
    let investments: HashSet<&Commodity> = uses
        .filter(|(_, (costed, spent))| *costed > 0 && costed >= spent)
        .map(|(commodity, _)| commodity)
        .collect();
    let mut counts: Vec<(&Commodity, usize)> = Vec::new();
    let money = amounts()
        .map(|amount| {
            if is_unit(amount) {
                paid_in(amount)
            } else {
                amount
            }
        })
        .map(|amount| &amount.commodity)
        .filter(|commodity| !investments.contains(commodity));
    for commodity in money {
        match counts.iter_mut().find(|(seen, _)| *seen == commodity) {
            Some((_, count)) => *count += 1,
            None => counts.push((commodity, 1)),
        }
    }
    let mut best: Option<(&Commodity, usize)> = None;
    for (commodity, count) in counts {
        let beats_current = best.as_ref().is_none_or(|(_, current)| count > *current);
        if beats_current {
            best = Some((commodity, count));
        }
    }
    if let Some((commodity, _)) = best {
        return commodity.clone();
    }
    match &journal.commodity_styles[..] {
        [(commodity, _)] if !investments.contains(commodity) => commodity.clone(),
        _ => Commodity(String::new()),
    }
}

/// What `amount` cost, or itself.
fn paid_in(amount: &Amount) -> &Amount {
    let cost = amount.cost.as_ref().map(|cost| &cost.amount);
    let lot = || amount.lot_cost().map(|cost| &cost.amount);
    cost.or_else(lot).unwrap_or(amount)
}

/// Which of the TARGET journal's accounts a QuickBooks line's per-line `Name`
/// becomes a `customer:` tag on: revenue (by resolved
/// root type), `kpi: deferred-revenue`, and receivables (declared
/// `kpi: receivable`, or the documented name fallback inside
/// [`kpi_resolver`]). Classification is by the journal's own declarations,
/// never by the QuickBooks account's name, so a vendor on an expense line or an
/// employee on a payroll line is left exactly as it was.
///
/// Built once per batch: both maps are read off the journal's `account`
/// directives, and the type resolution is memoized per account name.
struct CustomerLines {
    roles: std::collections::BTreeMap<String, KpiRole>,
    types: AccountTypes,
}

impl CustomerLines {
    fn new(journal: &Journal, declaring: &[qb_accounts::NewDeclaration]) -> Self {
        let new = declaring.iter().map(qb_accounts::NewDeclaration::as_read);
        let accounts: Vec<_> = journal.accounts.iter().cloned().chain(new).collect();
        Self {
            roles: declared_kpi_roles(&accounts),
            types: AccountTypes::from_declared(declared_types(&account_decls_from(&accounts))),
        }
    }

    /// True when a line posting to `account` should carry its `Name` as the
    /// customer.
    fn takes_customer(&self, account: &str) -> bool {
        self.types.is_type(account, AccountType::Revenue)
            || matches!(
                kpi_resolver(&self.roles, &self.types)(account),
                Some(KpiRole::DeferredRevenue | KpiRole::Receivable)
            )
    }
}

fn journal_status(status: ImportStatus) -> Status {
    match status {
        ImportStatus::Unmarked => Status::Unmarked,
        ImportStatus::Pending => Status::Pending,
        ImportStatus::Cleared => Status::Cleared,
    }
}

/// [`build_transaction`]'s result.
struct Built {
    transaction: Transaction,
    /// For each posting, whether the source says it is reconciled.
    reconciled: Vec<bool>,
    /// See [`Classified::noted`].
    noted: Option<usize>,
}

/// `qb_txn` as a journal entry. Each of `transfers` is one of its postings, and
/// keeps a line of its own.
fn build_transaction(
    journal: &Journal,
    qb_txn: &QbTransaction,
    source: ImportSource,
    names: &SourceNames<'_>,
    commodity: &Commodity,
    customer_lines: &CustomerLines,
    transfers: &[(usize, String)],
) -> Result<Built, AppError> {
    let postings: Vec<(Posting, bool)> = qb_txn
        .postings
        .iter()
        .map(|posting| {
            let built = build_posting(
                journal,
                qb_txn,
                posting,
                source,
                names,
                commodity,
                customer_lines,
            )?;
            Ok((built, posting.reconciled))
        })
        .collect::<Result<_, AppError>>()?;
    let noted = qb_txn.postings.iter().position(|p| p.notes_on_entry);
    let noted = noted.map(|at| postings[at].clone());
    let (postings, reconciled): (Vec<Posting>, Vec<bool>) =
        merge_same_account_postings(&qb_txn.id, postings, |at| {
            // One that moves nothing is no transfer, and goes with another.
            let is_other = transfers.iter().any(|(leg, _)| *leg == at);
            is_other && !qb_txn.postings[at].amount.is_zero()
        })?
        .into_iter()
        .unzip();
    // What merging keeps is the first line that says the same.
    let noted = noted.and_then(|(noted, _)| {
        postings.iter().position(|posting| {
            posting.account == noted.account
                && posting.comment == noted.comment
                && posting.status == noted.status
        })
    });
    let transaction = Transaction {
        account_prefix: None,
        // Placeholder; the editor reassigns file-order indices on reparse —
        // the same convention `edit_api::build_transaction` follows.
        index: Tindex(0),
        date: qb_txn.date.clone(),
        date2: None,
        status: journal_status(qb_txn.status),
        code: code_for(qb_txn, source),
        description: qb_import::description_for(qb_txn),
        comment: header_comment(qb_txn, source),
        preceding_comment: String::new(),
        tags: Vec::new(),
        postings,
        source_span: (
            SourcePos { line: 1, column: 1 },
            SourcePos { line: 1, column: 1 },
        ),
        source_file: PathBuf::new(),
    };
    Ok(Built {
        transaction,
        reconciled,
        noted,
    })
}

/// The entry's own notes, then its id: the tag [`reimport::ID_TAG`] names, by
/// which importing again knows it. A note that is the entry's description
/// already isn't written twice.
fn header_comment(qb_txn: &QbTransaction, source: ImportSource) -> String {
    let own = qb_txn.postings.iter().filter(|p| p.notes_on_entry);
    let notes = notes_text(own.flat_map(QbPosting::notes), source);
    let said = notes == journal_text::comment(&qb_import::description_for(qb_txn));
    let id = format!("{}: {}", reimport::ID_TAG, qb_txn.id);
    if notes.is_empty() || said {
        format!("{id}\n")
    } else {
        format!("{notes}, {id}\n")
    }
}

/// Someone's notes as one comment, with a slash between them: `Roof repair /
/// second half`. Made safe by [`journal_text::comment`], except for hledger's
/// own CSV, whose memo column is a journal comment already: its tags and dates
/// are meant.
fn notes_text<'a>(notes: impl Iterator<Item = &'a str>, source: ImportSource) -> String {
    let notes: Vec<&str> = notes
        .map(str::trim)
        .filter(|note| !note.is_empty())
        .collect();
    let notes = notes.join(" / ");
    match source {
        ImportSource::HledgerCsv => journal_text::single_line(&notes).trim().to_string(),
        _ => journal_text::comment(&notes),
    }
}

/// The transaction's hledger code: a QIF check number (`N`), or nothing.
///
/// QuickBooks' `Num` is deliberately NOT written: imports made by earlier versions
/// carry no code, and writing one now would make every one of them differ on
/// re-import. A code ends at `)` in hledger, so brackets and anything that
/// would break the line are dropped.
fn code_for(qb_txn: &QbTransaction, source: ImportSource) -> String {
    if source == ImportSource::QuickBooks {
        return String::new();
    }
    qb_txn
        .num
        .as_deref()
        .map(journal_text::code)
        .unwrap_or_default()
}

/// Combine postings that resolved to the SAME account and carry an IDENTICAL
/// memo and `class`/`customer`/`vendor` tags, summing their amounts.
///
/// QuickBooks can legitimately split one account's real effect across
/// several rows of one Journal Entry — a payroll entry touching `…:Benefits`
/// three times, one of them `$0.00`, is a real, reported shape. Repeated
/// postings to the same account are valid hledger on their own (they simply
/// sum for balance purposes), but writing them out separately means writing
/// an EXPLICIT `0.00` whenever rows to the same account happen to cancel —
/// and a transaction with more than one such explicit zero is one stray
/// external reformat away from hledger's "there can't be more than one real
/// posting with no amount" refusal (an hledger-based format-on-save tool
/// doing exactly that, turning `0.00` into a blank/elided amount, is what
/// surfaced this). Merging first removes the zero rows this way rather than
/// just writing around them.
///
/// memo and class/customer/vendor must match EXACTLY (confirmed with the
/// user, since this is real financial data): two postings to the same account
/// with a DIFFERING memo or tag — already folded into each
/// [`Posting::comment`] by [`build_posting`]/[`posting_comment`] by the time
/// this runs, so comparing the rendered comment IS comparing all four — are
/// kept separate rather than merged, so no per-line detail is ever silently
/// combined or dropped. Order-preserving: a merged posting stays at its
/// FIRST occurrence's position. Since only rows with identical comments
/// merge, there is no "whose comment wins" question.
///
/// That includes a `customer:` DERIVED from the line's own `Name`:
/// it is written into the comment before this runs, so two revenue lines for
/// different customers can never be summed into one.
///
/// Each posting comes with whether the source says it is reconciled. Lines on
/// which that or the clearing mark differs are not summed either: what is left
/// could say neither. Nor are those `is_transfer` says are the other side of a
/// transfer, by their places: each is an entry of another account's register, which
/// has to find it here.
///
/// # Errors
/// [`AppError::BadRequest`], naming `id`, if summing two real QuickBooks
/// amounts overflows `Dec`'s `i128` mantissa — not reachable by any
/// real-world dollar figure, but every other arithmetic step in this
/// pipeline (`qb_journal::close`'s own balance sum chief among them) refuses
/// rather than panics on the same, so this does too.
fn merge_same_account_postings(
    id: &str,
    postings: Vec<(Posting, bool)>,
    is_transfer: impl Fn(usize) -> bool,
) -> Result<Vec<(Posting, bool)>, AppError> {
    let mut merged: Vec<(Posting, bool)> = Vec::with_capacity(postings.len());
    // Where each was before.
    let mut from: Vec<usize> = Vec::with_capacity(postings.len());
    for (at, (posting, reconciled)) in postings.into_iter().enumerate() {
        let existing = merged
            .iter_mut()
            .zip(&from)
            .find(|((other, other_reconciled), from)| {
                !(is_transfer(at) || is_transfer(**from))
                    && other.account == posting.account
                    && other.comment == posting.comment
                    && other.status == posting.status
                    && *other_reconciled == reconciled
                    // Units at a price are a trade each: never summed.
                    && is_plain_money(other)
                    && is_plain_money(&posting)
            });
        match existing {
            Some(((target, _), _)) => {
                let summed = target.amounts[0]
                    .quantity
                    .add(posting.amounts[0].quantity)
                    .map_err(|_| {
                        AppError::BadRequest(format!(
                            "transaction {id}: merging repeated postings to {} overflowed",
                            posting.account.0
                        ))
                    })?;
                target.amounts[0].quantity = summed;
            }
            None => {
                merged.push((posting, reconciled));
                from.push(at);
            }
        }
    }
    Ok(merged)
}

fn build_posting(
    journal: &Journal,
    qb_txn: &QbTransaction,
    posting: &QbPosting,
    source: ImportSource,
    names: &SourceNames<'_>,
    commodity: &Commodity,
    customer_lines: &CustomerLines,
) -> Result<Posting, AppError> {
    // The caller checks every account resolves before building anything, so
    // this is a broken invariant, reported as one rather than a panic.
    let account = names.resolve(&posting.account).ok_or_else(|| {
        AppError::Internal(format!(
            "Internal error: the QuickBooks account {:?} has no account in the journal, \
             though every account was checked before the import was built.",
            posting.account
        ))
    })?;
    let name_is_customer = customer_lines.takes_customer(&account);
    let money = Amount {
        commodity_as_written: None,
        commodity: commodity.clone(),
        quantity: posting.amount,
        style: infer_style(journal, commodity, posting.amount.places),
        cost: None,
        lot: None,
    };
    let amount = match &posting.units {
        Some(units) => units_amount(journal, units, money),
        None => money,
    };
    let comment = posting_comment(posting, source, name_is_customer);
    let (date, date2) = journal_text::posting_dates(&comment, &qb_txn.date);
    Ok(Posting {
        account_as_written: None,
        status: posting.status.map_or(Status::Unmarked, journal_status),
        ptype: PostingType::Regular,
        account: AccountName(account),
        amounts: vec![amount],
        balance_assertion: None,
        date,
        date2,
        comment,
        tags: Vec::new(),
        generated: None,
        elided: false,
        lot: None,
        lot_marks: ledgeline_core::model::LotMarks::default(),
    })
}

/// A posting of plain money: one amount with no cost. Only these merge.
fn is_plain_money(posting: &Posting) -> bool {
    matches!(posting.amounts.as_slice(), [amount] if !amount.is_annotated())
}

/// `units` of a security, priced so they are worth exactly `money`:
/// `40 ACME @ $50.00` when the source's per-unit price times the quantity is
/// exactly the posting's amount, else `40 ACME @@ $2004.95` (the total, as a
/// positive amount, which is how hledger writes a total cost).
fn units_amount(journal: &Journal, units: &Units, money: Amount) -> Amount {
    let commodity = Commodity(units.commodity.clone());
    let style = infer_style(journal, &commodity, units.quantity.places);
    let exact_price = units.price.filter(|price| {
        price
            .mul(units.quantity)
            .is_ok_and(|value| value == money.quantity)
    });
    let cost = match exact_price {
        Some(price) => Cost {
            kind: CostKind::Unit,
            amount: Amount {
                style: infer_style(journal, &money.commodity, price.places),
                quantity: price,
                ..money
            },
            inferred: false,
        },
        None => Cost {
            kind: CostKind::Total,
            amount: Amount {
                quantity: money.quantity.abs().unwrap_or(money.quantity),
                ..money
            },
            inferred: false,
        },
    };
    Amount {
        commodity_as_written: None,
        commodity,
        quantity: units.quantity,
        style,
        cost: Some(Box::new(cost)),
        lot: None,
    }
}

/// `class`/`customer`/`vendor` folded into the posting comment as tags — per
/// direct instruction, preserved
/// rather than discarded even though hledger has no equivalent field for any
/// of the three.
///
/// The row's own `memo` (QuickBooks' per-line Description) leads the comment
/// as plain note text, ahead of the tags. It was once left out entirely, and
/// that was a real data-loss bug, not a style choice: a nine-line revenue
/// recognition Journal Entry with one customer per line and one description per
/// line built eighteen postings whose comments were all empty. So
/// [`merge_same_account_postings`] summed them into one debit and one credit,
/// and nothing in the written journal said which customer accounted for which
/// part of the total. With the memo in the comment, rows with different memos
/// can never merge.
///
/// The memo is someone's prose, so it is written as [`notes_text`] makes it: a
/// memo of `8841: Harbor` or `due [12/31]` must not become a tag or a posting
/// date. Each tag's value goes through [`journal_text::tag_value`], since
/// hledger ends one at a comma (`customer: Acme, Inc.` reads as `Acme`).
///
/// Notes about the whole entry ([`QbPosting::notes_on_entry`]) are not here:
/// see [`header_comment`]. A line with a day of its own gets hledger's `date:`. One
/// with several classes gets a `class:` tag for
/// each.
///
/// `name_is_customer` (see [`CustomerLines`]): the line posts to a revenue,
/// deferred-revenue or receivable account, so when it has no Customer column
/// value its own `Name` cell is written as `customer:` instead. A Customer
/// column value always wins.
fn posting_comment(posting: &QbPosting, source: ImportSource, name_is_customer: bool) -> String {
    let memo = (!posting.notes_on_entry)
        .then(|| notes_text(posting.notes(), source))
        .filter(|memo| !memo.is_empty());
    let customer = posting
        .customer
        .as_deref()
        .or_else(|| posting.name.as_deref().filter(|_| name_is_customer));
    let classes = posting.class.iter().chain(&posting.more_classes);
    let tags = classes
        .map(|class| ("class", Some(class.as_str())))
        .chain([
            ("customer", customer),
            ("vendor", posting.vendor.as_deref()),
            ("date", posting.date.as_deref()),
        ])
        .filter_map(|(name, value)| {
            value.map(|value| match name {
                "date" => format!("{name}:{value}"),
                _ => format!("{name}: {}", journal_text::tag_value(value)),
            })
        });
    let segments: Vec<String> = memo.into_iter().chain(tags).collect();
    if segments.is_empty() {
        String::new()
    } else {
        format!("{}\n", segments.join(", "))
    }
}

// ===========================================================================
// Commit: refuse unmapped accounts, write, report
// ===========================================================================

pub(crate) fn run_commit(
    state: &AppState,
    request: &WireQbCommitRequest,
) -> Result<WireQbCommit, AppError> {
    let (_, stage) = resolve_stage(state, &request.stage_id)?;
    let scope = UpdateScope::from_request(request.update_changed, request.update_ids.as_deref())?;
    let mode = parse_mode(request.mode.as_deref())?;
    let list = stage.account_list();
    let (parsed, ids) = stage.journal_with(&request.fixes, &state.snapshot().raw)?;
    let answers = answers_of(&parsed, &state.snapshot().raw, &request.mapping)?;
    let naming = Naming {
        fill: request.fill_details,
        ..Naming::answered(answers.complete()?, list.as_ref())
    };
    commit_scoped(
        state,
        &parsed,
        &ids,
        mode,
        &naming,
        &scope,
        &QbReview {
            overrides: &request.overrides,
            journal_edits: &request.journal_edits,
            into_reconciled: request.into_reconciled,
            same: &request.same,
        },
    )
}

/// Classify every parsed transaction by id, refuse if any account is
/// unmapped, otherwise build and write the new ones, and report ordering.
///
/// This is [`run_commit`]'s own body from "unmapped accounts block the
/// write" onward, factored out so it takes a
/// [`QbJournal`] **directly** instead of a `stageId` — the CLI
/// (`import_api::cli_import_qb_journal`) has no stage at all, it reads the
/// file and parses it right there, so a `stageId`-shaped entry point would
/// force it to fake one. `run_commit` above is now a thin `resolve_stage` +
/// call to this. There is exactly one write path: nothing downstream of the
/// unmapped-accounts check is duplicated anywhere else in this crate.
pub(crate) fn commit_journal(
    state: &AppState,
    parsed: &QbJournal,
    mode: Option<NameMode>,
    naming: &Naming<'_>,
    update_changed: bool,
    review: &QbReview<'_>,
) -> Result<WireQbCommit, AppError> {
    let scope = UpdateScope::all_if(update_changed);
    let ids = ProblemIds::of(parsed);
    commit_scoped(state, parsed, &ids, mode, naming, &scope, review)
}

/// [`commit_journal`] with a per-id [`UpdateScope`] instead of the CLI's
/// all-or-nothing flag.
fn commit_scoped(
    state: &AppState,
    parsed: &QbJournal,
    ids: &ProblemIds,
    mode: Option<NameMode>,
    naming: &Naming<'_>,
    scope: &UpdateScope,
    review: &QbReview<'_>,
) -> Result<WireQbCommit, AppError> {
    crate::review_api::check_edits(review.journal_edits)?;
    let ClassifiedExport {
        snapshot,
        mut built,
        known,
        marks,
        mode,
    } = classify_parsed(state, parsed, mode, naming)?;
    scope.check(&built, parsed.source)?;
    let redactor = Redactor::for_journal(&snapshot.raw);
    let id_matches = wire_id_matches(
        &reimport::build_index(&snapshot.raw, reimport::ID_TAG),
        &built,
        &redactor,
    );
    let problems = WireProblems::of(parsed, ids, &redactor);
    let edited: HashSet<&str> = review.overrides.iter().map(|o| o.id.as_str()).collect();
    // The list was of the entries as the file has them.
    let left_out = import_similar::mark(
        review.same,
        &snapshot,
        parsed.source,
        &mut built,
        &known,
        &edited,
        review.journal_edits,
    )?;
    let left_out: Vec<WireSimilar> = left_out
        .iter()
        .map(|pair| import_similar::wire(&snapshot.raw, &built, pair, &redactor))
        .collect();
    let matched: Vec<String> = built
        .iter()
        .filter(|row| row.same.is_some())
        .map(|row| row.id.clone())
        .collect();
    let matched: HashSet<&str> = matched.iter().map(String::as_str).collect();
    apply_overrides(
        &snapshot.raw,
        &mut built,
        review.overrides,
        scope,
        parsed.source,
    )?;
    let marks = marks.as_ref();
    let nothing_to_write = {
        let index = reimport::build_index(&snapshot.raw, reimport::ID_TAG);
        let editable = import_marks::editable_from(&snapshot);
        let none = std::collections::BTreeSet::new();
        // An import that adds something is planned below, once.
        let adds = built.iter().any(Classified::is_added);
        let (declares, _) = naming.declarations(&snapshot.raw, parsed, mode);
        if adds || !review.journal_edits.is_empty() || !declares.is_empty() {
            None
        } else {
            let (write, planned) = import_marks::plan(
                &snapshot.raw,
                &index,
                &built,
                scope,
                naming.fill,
                marks,
                &editable,
                &none,
            )?;
            write.is_empty().then_some(planned)
        }
    };
    let report = |journal: &Journal, planned: &PlannedMarks| {
        import_marks::report(marks, journal, planned, &Redactor::for_journal(journal))
    };
    let filled = |planned: &PlannedMarks, accounts: &[AccountChange]| {
        naming.fill.then(|| WireFill {
            counts: details::Counts::of(&planned.found),
            accounts: accounts.len(),
            marked: planned.recorded_held(),
            marks: WireMarks::default(),
        })
    };
    // What the import comes to, read from the journal as it is afterwards.
    let outcome = |written: &HashSet<&str>| {
        let snapshot = state.snapshot();
        let redactor = Redactor::for_journal(&snapshot.raw);
        let names = naming.names(&snapshot.raw, parsed, mode);
        let balances =
            import_arrival::balances(&snapshot.raw, parsed, |name| names.resolve(name), &redactor)?;
        let (arrival, failed) =
            match import_arrival::after(state, parsed, written, &edited, &matched, |name| {
                names.resolve(name)
            }) {
                Ok(check) => (check, None),
                // The import is saved. Not being able to check it is no reason to
                // say that it isn't.
                Err(error) => (None, Some(redactor.apply(&error.to_string()))),
            };
        let arrival = arrival.map(|check| import_arrival::wire(check, &redactor));
        Ok::<_, AppError>((balances, arrival, failed))
    };
    if let Some(planned) = nothing_to_write {
        let (balances, arrival, arrival_failed) = outcome(&HashSet::new())?;
        return Ok(WireQbCommit {
            arrival,
            arrival_failed,
            balances,
            imported: 0,
            updated: 0,
            updated_ids: Vec::new(),
            id_matches,
            ordering: qb_ordering(&snapshot, &[], 0),
            overrides: 0,
            journal_edited: 0,
            declared: WireQbDeclared {
                skipped: naming.batch.skipped.clone(),
                ..WireQbDeclared::default()
            },
            not_remembered: Vec::new(),
            problems,
            marks: report(&snapshot.raw, &planned),
            filled: filled(&planned, &[]),
            same: left_out.len(),
            left_out,
        });
    }

    let mut planned = PlannedMarks::default();
    let mut not_remembered = Vec::new();
    let mut accounts = Vec::new();
    let writes = Writes {
        parsed,
        built: &built,
        scope,
        naming,
        marks,
        mode,
    };
    let written = edit_api::write_import(
        state,
        review.into_reconciled,
        review.journal_edits,
        InsertPosition::DateOrdered,
        &mut |editor, refused| {
            let write;
            (write, planned, not_remembered) = writes.plan(editor, refused)?;
            if naming.fill {
                accounts = naming.missing(editor.journal(), parsed, mode, &|file| {
                    crate::qb_accounts_api::inside(editor, file).is_some()
                });
            }
            Ok(write)
        },
    )?;

    // The write already republished the snapshot; read it fresh here so the
    // ordering check sees the bytes it just wrote.
    let snapshot = state.snapshot();
    let ordering = qb_ordering(&snapshot, &written.touched, written.sorted);
    let redactor = Redactor::for_journal(&snapshot.journal);
    let new = built
        .iter()
        .filter(|row| row.is_added())
        .map(|row| row.id.as_str());
    let replaced = written.replaced_ids.iter().map(String::as_str);
    let (balances, arrival, arrival_failed) = outcome(&new.chain(replaced).collect())?;
    Ok(WireQbCommit {
        arrival,
        arrival_failed,
        balances,
        imported: built.iter().filter(|row| row.is_added()).count(),
        updated: written.replaced_ids.len(),
        updated_ids: written
            .replaced_ids
            .iter()
            .map(|id| reported(&redactor, id))
            .collect(),
        id_matches,
        ordering,
        overrides: review.overrides.len(),
        journal_edited: review.journal_edits.len(),
        declared: written.declared,
        not_remembered: not_remembered
            .iter()
            .map(|name| reported(&redactor, name))
            .collect(),
        problems,
        marks: report(&snapshot.raw, &planned),
        filled: filled(&planned, &accounts),
        same: left_out.len(),
        left_out,
    })
}

/// What replacing the journal's copy of `id` with `incoming`, the entry built
/// from the export, would write. `None` when it would not be replaced: the id
/// is carried by other than exactly one transaction, so there is no way to say
/// which copy the export meant, or the only differences are in the fields a
/// replacement keeps. The one rule the commit, the command line's count and
/// the preview's per-conflict `updatable` follow.
///
/// The export's version wins on everything the source owns: date, description,
/// postings, accounts, amounts, memos. What it never exports, or what the user
/// changes while reconciling, is kept from the journal's copy instead, so
/// updating cannot wipe it: the status (`*`/`!`, on the entry and on each of
/// its lines), each line's `reconciled:` and `outstanding:` tags, the code, the
/// secondary date, and the header comment (which carries the `id:` tag and any
/// note written beside it). A code or a note the journal's copy hasn't got is
/// taken from the export.
pub(crate) fn replacement_for(
    index: &reimport::IdIndex<'_>,
    row: &Classified,
) -> Option<edit_api::Replacement> {
    let (id, incoming) = (row.id.as_str(), &row.transaction);
    if row.is_apart {
        return None;
    }
    let (existing, 1) = index.get(id)? else {
        return None;
    };
    // The entry is another's, and has this transfer in it. The other says more.
    let ids = reimport::ids_of(existing, reimport::ID_TAG);
    if ids.first() != Some(&id) && incoming.postings.len() < existing.postings.len() {
        return None;
    }
    let mut transaction = Transaction {
        index: existing.index,
        status: existing.status,
        code: if existing.code.is_empty() {
            incoming.code.clone()
        } else {
            existing.code.clone()
        },
        date2: existing.date2.clone(),
        comment: existing.comment.clone(),
        postings: with_marks_of(&existing.postings, &incoming.postings),
        ..incoming.clone()
    };
    transaction.comment = details::with_note(&transaction, incoming);
    // It is each transfer that the file has as one with it.
    for id in reimport::ids_of(incoming, reimport::ID_TAG) {
        if index.get(id).is_none() {
            transaction.comment = import_transfers::with_id(&transaction.comment, id);
        }
    }
    matches!(
        reimport::classify(index, id, &transaction, false),
        RowClassification::Conflicting { .. }
    )
    .then(|| edit_api::Replacement {
        index: existing.index,
        label: format!("{id} — {} {}", transaction.date, transaction.description),
        transaction,
    })
}

/// Which line of `existing` each of `incoming` replaces, and whether it has the
/// same amount: the one with its account and amount, else the next one left for
/// its account.
pub(crate) fn replaced_lines(
    existing: &[Posting],
    incoming: &[Posting],
) -> Vec<Option<(usize, bool)>> {
    let same = details::pair_postings(incoming, existing, false);
    let mut left: Vec<usize> = (0..existing.len())
        .filter(|at| !same.contains(&Some(*at)))
        .collect();
    let of_account = |posting: &Posting, left: &mut Vec<usize>| {
        let next = left
            .iter()
            .position(|&at| existing[at].account == posting.account)?;
        Some((left.remove(next), false))
    };
    incoming
        .iter()
        .zip(same)
        .map(|(posting, same)| match same {
            Some(at) => Some((at, true)),
            None => of_account(posting, &mut left),
        })
        .collect()
}

/// `incoming`, each line with the mark and the statement tags of the line of
/// `existing` it replaces. A line for an account the entry didn't have keeps its
/// own. One with another amount isn't reconciled any more, as the statement it
/// was on has the old amount. It says so: without a tag it would count as on the
/// first statement after its date.
fn with_marks_of(existing: &[Posting], incoming: &[Posting]) -> Vec<Posting> {
    incoming
        .iter()
        .zip(replaced_lines(existing, incoming))
        .map(|(posting, was)| {
            let Some((was, same_amount)) = was else {
                return posting.clone();
            };
            let was = &existing[was];
            let mut kept = Posting {
                status: was.status,
                ..posting.clone()
            };
            let reconciled = if same_amount {
                reconcile::RECONCILED
            } else {
                reconcile::OUTSTANDING
            };
            for (name, now) in [
                (reconcile::OUTSTANDING, reconcile::OUTSTANDING),
                (reconcile::RECONCILED, reconciled),
            ] {
                if let Some(value) = ledgeline_core::accrual::tag_value(&was.tags, name) {
                    reconcile::set_tag(&mut kept, now, Some(value));
                }
            }
            kept
        })
        .collect()
}

/// [`classify_report`]'s result: the three id-match counts, plus every
/// conflicting id and what differs about it.
///
/// The detail is there because a bare "1 conflicting" told a person nothing
/// they could act on. A transaction QuickBooks changed after it was first
/// imported (a line added to a Journal Entry, say) is left alone by design,
/// so the journal keeps the old figures, and the only place the difference
/// was ever reported was a count.
pub(crate) struct QbClassifyReport {
    pub(crate) new: usize,
    pub(crate) unchanged: usize,
    pub(crate) conflicting: usize,
    pub(crate) conflicts: Vec<import_api::CliQbConflict>,
    /// How many conflicts an `updateChanged` commit would replace — see
    /// [`replacement_for`] for the ones it would not.
    pub(crate) updatable: usize,
    /// What the commit would record of what the source says is reconciled.
    pub(crate) marks: WireMarks,
    /// What it would add to what the journal holds, when that was asked for.
    pub(crate) fill: Option<WireFill>,
    /// How many of `new` look like entries the journal has from elsewhere.
    pub(crate) similar: usize,
    /// What the commit would leave out of the books.
    pub(crate) arrival: Option<Check>,
}

/// Refuse what [`commit_journal`] would refuse, and ask what it would ask, with
/// nothing written.
pub(crate) fn check_commit(
    state: &AppState,
    parsed: &QbJournal,
    mode: NameMode,
    naming: &Naming<'_>,
    scope: &UpdateScope,
    into_reconciled: bool,
) -> Result<(), AppError> {
    let export = classify_parsed(state, parsed, Some(mode), naming)?;
    let writes = Writes {
        parsed,
        built: &export.built,
        scope,
        naming,
        marks: export.marks.as_ref(),
        mode: export.mode,
    };
    writes.check(state, into_reconciled)
}

/// The read-only half of [`commit_journal`]: classify `parsed`'s transactions
/// by id against `state`'s current journal, refusing (naming every unmapped
/// account, via [`unmapped_refusal`]) exactly as a commit would, but never
/// writing anything.
///
/// Used by the CLI's `--dry-run` for a QuickBooks Journal input
/// (`import_api::cli_import_qb_journal`), mirroring the CSV path's own "the
/// dry run always happens" rule (see `import_api::cli_import`'s doc comment)
/// rather than threading a `write: bool` through [`commit_journal`]: this
/// function's own work — an alias scan and an in-memory classify, no
/// subprocess, no I/O beyond `state.snapshot()` — costs nothing worth
/// avoiding, so a committing CLI run classifies twice (once here for the
/// report, once inside `commit_journal` for the write) exactly as a
/// committing CSV run pays for a real `hledger import --dry-run` subprocess
/// it does not strictly need either. The alternative (a `write` flag on
/// `commit_journal`) would leave that function's own contract — "the part of
/// `run_commit` from 'unmapped accounts block the write' onward", which
/// always writes — no longer accurately described by its name, and would let
/// a future caller pass `write: false` to the HTTP commit handler by mistake.
pub(crate) fn classify_report(
    state: &AppState,
    parsed: &QbJournal,
    mode: Option<NameMode>,
    naming: &Naming<'_>,
    scope: &UpdateScope,
) -> Result<QbClassifyReport, AppError> {
    let ClassifiedExport {
        snapshot,
        built,
        known,
        marks,
        mode,
    } = classify_parsed(state, parsed, mode, naming)?;
    let index = reimport::build_index(&snapshot.raw, reimport::ID_TAG);
    let matches = wire_id_matches(&index, &built, &Redactor::default());
    let (fill, filled) = if naming.fill {
        let writable = import_marks::in_folder(&snapshot);
        let accounts = naming.missing(&snapshot.raw, parsed, mode, &writable);
        let (fill, filled) =
            preview_fill(&snapshot, &index, &built, scope, marks.as_ref(), &accounts)?;
        (Some(fill), filled)
    } else {
        (None, HashSet::new())
    };
    let marks = preview_marks(
        &snapshot,
        &index,
        &built,
        scope,
        naming.fill,
        marks.as_ref(),
    )?;
    let names = naming.names(&snapshot.raw, parsed, mode);
    let arrival = import_arrival::before(
        parsed,
        &snapshot.raw,
        &index,
        &built,
        |row| scope.writes(row),
        |row| filled.contains(&row.id),
        |name| names.resolve(name),
    )?;
    let similar = import_similar::find(&snapshot, parsed.source, &built, &known).len();
    let updatable = built
        .iter()
        .filter(|row| matches!(row.classification, RowClassification::Conflicting { .. }))
        .filter(|row| replacement_for(&index, row).is_some())
        .count();
    let conflicts = built
        .into_iter()
        .filter_map(|row| match row.classification {
            RowClassification::Conflicting { diffs, .. } => {
                Some(import_api::CliQbConflict { id: row.id, diffs })
            }
            _ => None,
        })
        .collect();
    Ok(QbClassifyReport {
        new: matches.new,
        unchanged: matches.unchanged,
        conflicting: matches.conflicting_total,
        conflicts,
        updatable,
        marks,
        fill,
        similar,
        arrival,
    })
}

/// [`classify_parsed`]'s result.
pub(crate) struct ClassifiedExport {
    /// The journal it was classified against.
    pub(crate) snapshot: Arc<crate::Snapshot>,
    pub(crate) built: Vec<Classified>,
    pub(crate) known: import_transfers::Known,
    /// `None` for a source that doesn't say what is reconciled.
    pub(crate) marks: Option<Marks>,
    pub(crate) mode: NameMode,
}

/// The refusal-or-classify step [`commit_journal`]/[`classify_report`] both
/// start from: a look at every name, then either the [`unmapped_refusal`] (naming
/// every account nothing answers for) or [`build_and_classify`]'s result.
/// The one place this check's wording is written, so both callers — and both
/// the HTTP and CLI doors reaching them — refuse in the exact same words.
///
/// What `naming` declares is read as declared already, and isn't refused.
pub(crate) fn classify_parsed(
    state: &AppState,
    parsed: &QbJournal,
    mode: Option<NameMode>,
    naming: &Naming<'_>,
) -> Result<ClassifiedExport, AppError> {
    let snapshot = state.snapshot();
    let mode = mode_for(parsed, &snapshot.raw, mode)?;
    let index = reimport::build_index(&snapshot.raw, reimport::ID_TAG);
    let original = parsed;
    let names = naming.names(&snapshot.raw, parsed, mode);
    let parsed = &*qb_import::under_earlier_names(parsed, |name| names.resolve(name), &index);
    match mode {
        NameMode::Rename => {
            let unmapped =
                qb_import::unmapped_accounts(|name| names.resolve(name), &parsed.transactions);
            if !unmapped.is_empty() {
                return Err(unmapped_refusal(&unmapped, parsed.source));
            }
        }
        NameMode::Keep => {
            let mut plan = qb_accounts::keep_plan(parsed, &snapshot.raw, None);
            plan.pending
                .retain(|account| !naming.declaring.contains(&account.source));
            if !plan.pending.is_empty() {
                return Err(undeclared_refusal(&plan.pending));
            }
        }
    }
    let (declaring, _) = naming.declarations(&snapshot.raw, original, mode);
    let mut built = build_and_classify(&snapshot.raw, &index, &names, parsed, &declaring.declare)?;
    let known = import_transfers::join(parsed, |name| names.resolve(name), &snapshot, &mut built);
    let marks = Some(Marks::of(original, parsed, |name| names.resolve(name)));
    drop(names);
    Ok(ClassifiedExport {
        snapshot,
        built,
        known,
        marks,
        mode,
    })
}

/// The keep-mode analogue of [`unmapped_refusal`]: accounts kept by name must
/// be declared, with a type, before anything is written under them.
pub(crate) fn undeclared_refusal(pending: &[qb_accounts::KeepAccount]) -> AppError {
    AppError::BadRequest(format!(
        "these QuickBooks accounts aren't declared yet, so nothing was written: {}. Declare each \
         with a type (POST /api/import/qb-journal/declare, or give the Account List) and try \
         again.",
        pending
            .iter()
            .map(|account| account.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// "These QuickBooks accounts have no matching alias…" — written once so the
/// HTTP `commit` route and the CLI's non-interactive refusal (which has
/// nobody to prompt, so it names the same accounts and stops)
/// say the identical sentence.
fn unmapped_refusal(unmapped: &[String], source: ImportSource) -> AppError {
    AppError::BadRequest(format!(
        "these {} accounts have no matching alias and no `original:` tag, so nothing was \
         written: {}. Say which account each one is, in Ledgeline's Import screen or on the \
         account itself (`account expenses:food  ; original: Food`), and try again.",
        source.label(),
        unmapped.join(", ")
    ))
}

/// A journal id for `path`: relative to the main file's own directory,
/// forward-slash separated — the same shape `journals::targets` produces
/// (`journals::relative_id`'s algorithm, not re-exported, so reproduced here
/// rather than widening that module's public surface for one caller).
/// `None` when `path` is not below the journal's own directory.
fn journal_id_for(journal: &Journal, path: &Path) -> Option<String> {
    let root = journal.source_files.first()?.parent()?;
    let relative = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = relative
        .components()
        .map(|component| match component {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    parts
        .filter(|parts| !parts.is_empty())
        .map(|parts| parts.join("/"))
}

/// [`journal_id_for`], falling back to `path`'s bare file name when it is not
/// below the journal's own directory (should not happen for anything in
/// [`Journal::source_files`], but a display handle must never be an empty
/// string).
pub(crate) fn journal_handle(journal: &Journal, path: &Path) -> String {
    journal_id_for(journal, path).unwrap_or_else(|| {
        path.file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    })
}

/// Whether each file the import touched is still in date order, read back
/// through the journal's vault (`snapshot`'s storage). A file that cannot be
/// read back is left out rather than failing an import that already landed.
/// `sorted` is how many transactions the `autoSortJournal` preference already
/// moved.
fn qb_ordering(snapshot: &crate::Snapshot, touched: &[PathBuf], sorted: usize) -> WireQbOrdering {
    let journal = &snapshot.journal;
    let storage = snapshot.storage();
    let mut files = Vec::new();
    let mut in_order = true;
    for path in touched {
        let Some(text) = storage.as_ref().and_then(|location| {
            let file = location.path_of(path)?;
            location.vault().read_to_string(&file).ok()
        }) else {
            continue;
        };
        let (file_in_order, moves) = match sort::plan(&text) {
            Ok(plan) => (
                plan.unchanged,
                plan.moves.iter().map(WireMove::from).collect(),
            ),
            // A journal `sort::plan` will not touch (a yearless date) is still
            // a journal this import just wrote into successfully; report it as
            // in order rather than failing an import that has already landed.
            Err(_) => (true, Vec::new()),
        };
        in_order &= file_in_order;
        files.push(WireQbFileOrdering {
            journal_id: journal_handle(journal, path),
            in_order: file_in_order,
            moves,
        });
    }
    WireQbOrdering {
        in_order,
        files,
        sorted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::{Dec, parse_journal};

    fn journal(text: &str) -> Journal {
        parse_journal(text, "t.journal").expect("the fixture parses")
    }

    fn quickbooks(txn: &QbTransaction) -> QbJournal {
        let format = ledgeline_core::rules::generate::DateFormatGuess {
            format: "%m/%d/%Y".to_string(),
            confidence: 1.0,
            ambiguous: false,
        };
        QbJournal::new(vec![txn.clone()], format, ImportSource::QuickBooks)
    }

    #[test]
    fn a_sample_amount_renders_through_the_clamped_renderer() {
        let posting = |amount| QbPosting::new("1000 Checking", amount);
        let txn = QbTransaction {
            id: "1".to_string(),
            date: "2026-01-01".to_string(),
            transaction_type: "Deposit".to_string(),
            num: None,
            name: None,
            postings: vec![posting(Dec::new(-1250, 2)), posting(Dec::new(1, u32::MAX))],
            status: ledgeline_core::qb_journal::ImportStatus::Unmarked,
        };
        let sample = wire_sample(&txn);
        assert_eq!(sample.postings[0], "1000 Checking  -12.50");
        // `"0".repeat(places)` unclamped asked for four gigabytes here.
        assert!(
            sample.postings[1].len() < 300,
            "{}",
            sample.postings[1].len()
        );
    }

    /// The scratch journal `qb_journal_endpoints.rs` tests against, and the
    /// ordinary shape of a real journal: `$` amounts throughout, no `D`
    /// directive anywhere. `default_commodity` is `None` here, and the ONLY
    /// evidence of what this journal is denominated in is its own postings.
    #[test]
    fn with_no_default_directive_the_journals_own_dollar_amounts_win() {
        let journal = journal(
            "2026-01-01 opening balances\n    assets:bank:checking  $1000.00\n    equity:opening\n",
        );
        assert_eq!(journal.default_commodity, None);
        assert_eq!(commodity_for(&journal), Commodity("$".to_string()));
    }

    #[test]
    fn a_declared_default_commodity_wins_even_over_a_more_frequent_one() {
        let journal = journal(
            "D EUR 1,000.00\n\
             2026-01-01 a\n    x  EUR1.00\n    y\n\n\
             2026-01-02 b\n    x  $1.00\n    y\n\n\
             2026-01-03 c\n    x  $1.00\n    y\n",
        );
        assert_eq!(
            commodity_for(&journal),
            Commodity("EUR".to_string()),
            "the declared default outranks a commodity used more often"
        );
    }

    #[test]
    fn with_no_default_and_no_amounts_anywhere_there_is_no_commodity_to_prefer() {
        let journal = journal("2026-01-01 a\n    x  1\n    y  -1\n");
        assert_eq!(commodity_for(&journal), Commodity(String::new()));
    }

    #[test]
    fn a_tied_frequency_is_broken_by_first_occurrence() {
        let journal = journal(
            "2026-01-01 a\n    x  $1.00\n    y\n\n\
             2026-01-02 b\n    x  EUR1.00\n    y\n",
        );
        assert_eq!(
            commodity_for(&journal),
            Commodity("$".to_string()),
            "both commodities appear once; the one seen first wins"
        );
    }

    /// A brokerage's shares are bought with the money, and aren't it.
    #[test]
    fn shares_are_never_the_money_however_often_they_are_posted() {
        let bought = journal(
            "commodity $1000.00\n\
             2026-01-01 a\n    x:ACME  1 ACME @ $2.00\n    x  $-2.00\n\n\
             2026-01-02 b\n    x:ACME  1 ACME @ $2.00\n    x:ACME  1 ACME @ $2.00\n    x\n\n\
             2026-01-03 c\n    x:ACME  -1 ACME\n    y:ACME  1 ACME\n",
        );
        assert_eq!(commodity_for(&bought), Commodity("$".to_string()));
        // Its price is the only money there is.
        let paid_by_transfer =
            journal("2026-01-01 a\n    x  1 ACME @ $2.00\n    y  -1 ACME @ $2.00\n");
        assert_eq!(commodity_for(&paid_by_transfer), Commodity("$".to_string()));
        // Held by lot.
        let lots = journal("2026-01-01 a\n    x  1 ACME {$2.00}\n    y  -1 ACME {$2.00}\n");
        assert_eq!(commodity_for(&lots), Commodity("$".to_string()));
        // Money that was bought is money.
        let euros = journal(
            "2026-01-01 a\n    assets:bank  EUR 10 @ $1.10\n    assets:usd\n\n\
             2026-01-02 b\n    assets:bank  EUR -5\n    expenses:food  EUR 5\n",
        );
        assert_eq!(commodity_for(&euros), Commodity("EUR".to_string()));
    }

    /// The real report: a freshly-split multi-file journal whose main file
    /// declares `commodity $1,000.00` (hledger's DISPLAY-STYLE directive) but
    /// has no `D` line and, because the split just happened, no transactions
    /// anywhere yet for the frequency fallback to learn from.
    #[test]
    fn a_lone_declared_commodity_style_wins_when_there_is_nothing_else_to_go_on() {
        let journal = journal("commodity $1,000.00\n");
        assert_eq!(journal.default_commodity, None);
        assert!(journal.transactions.is_empty());
        assert_eq!(
            commodity_for(&journal),
            Commodity("$".to_string()),
            "one declared commodity, with nothing else to prefer, is unambiguous"
        );
    }

    #[test]
    fn two_declared_commodity_styles_with_nothing_else_to_go_on_stays_bare() {
        let journal = journal("commodity $1,000.00\ncommodity EUR 1.000,00\n");
        assert!(journal.transactions.is_empty());
        assert_eq!(
            commodity_for(&journal),
            Commodity(String::new()),
            "two declared commodities is genuine ambiguity, not a signal to guess from"
        );
    }

    // -----------------------------------------------------------------------
    // merge_same_account_postings
    // -----------------------------------------------------------------------

    fn dollar_style() -> ledgeline_core::model::AmountStyle {
        ledgeline_core::model::AmountStyle {
            side: ledgeline_core::model::CommoditySide::Left,
            spaced: false,
            decimal_mark: Some('.'),
            digit_groups: None,
            precision: 2,
        }
    }

    fn posting(account: &str, comment: &str, cents: i128) -> Posting {
        Posting {
            account_as_written: None,
            status: Status::Unmarked,
            ptype: PostingType::Regular,
            account: AccountName(account.to_string()),
            amounts: vec![Amount {
                commodity_as_written: None,
                commodity: Commodity("$".to_string()),
                quantity: ledgeline_core::Dec::new(cents, 2),
                style: dollar_style(),
                cost: None,
                lot: None,
            }],
            balance_assertion: None,
            date: None,
            date2: None,
            comment: comment.to_string(),
            tags: Vec::new(),
            generated: None,
            elided: false,
            lot: None,
            lot_marks: ledgeline_core::model::LotMarks::default(),
        }
    }

    /// `postings` as lines the source says nothing about.
    /// `postings` merged, none of them reconciled.
    fn merged(id: &str, postings: Vec<Posting>) -> Vec<Posting> {
        let postings = postings.into_iter().map(|posting| (posting, false));
        let merged =
            merge_same_account_postings(id, postings.collect(), |_| false).expect("no overflow");
        merged.into_iter().map(|(posting, _)| posting).collect()
    }

    fn cents_of(posting: &Posting) -> i128 {
        posting.amounts[0].quantity.mantissa
    }

    #[test]
    fn repeated_postings_to_the_same_account_with_matching_tags_merge_and_sum() {
        // The exact reported shape: three "Benefits" rows, one of them $0.00.
        let postings = vec![
            posting("expenses:benefits", "", 608702),
            posting("expenses:benefits", "", 0),
            posting("expenses:benefits", "", 13451),
        ];
        let merged = merged("913", postings);
        assert_eq!(merged.len(), 1, "all three collapse into one posting");
        assert_eq!(cents_of(&merged[0]), 622153);
    }

    #[test]
    fn postings_with_differing_tags_are_never_merged() {
        let postings = vec![
            posting("expenses:benefits", "vendor: Acme", 10000),
            posting("expenses:benefits", "vendor: Beta", 5000),
        ];
        let merged = merged("1", postings);
        assert_eq!(
            merged.len(),
            2,
            "differing class/customer/vendor keeps postings separate, confirmed with the user"
        );
    }

    #[test]
    fn a_merge_group_that_sums_to_zero_still_writes_an_explicit_posting() {
        let postings = vec![
            posting("expenses:payroll-tax", "", 216795),
            posting("expenses:payroll-tax", "", -216795),
        ];
        let merged = merged("1", postings);
        assert_eq!(merged.len(), 1);
        assert_eq!(
            cents_of(&merged[0]),
            0,
            "a net-zero merge stays visible as an explicit posting, not dropped"
        );
    }

    #[test]
    fn merging_preserves_first_occurrence_order_and_leaves_unrelated_accounts_alone() {
        // Mirrors the reported transaction's own shape: Wages, Benefits,
        // PayrollTax, Benefits(0), PayrollTax(0), Wages, Benefits.
        let postings = vec![
            posting("assets:checking", "", -3639330),
            posting("expenses:wages", "", 2709939),
            posting("expenses:benefits", "", 608702),
            posting("expenses:payroll-tax", "", 216795),
            posting("expenses:benefits", "", 0),
            posting("expenses:payroll-tax", "", 0),
            posting("expenses:wages", "", 90443),
            posting("expenses:benefits", "", 13451),
        ];
        let merged = merged("913", postings);
        let accounts: Vec<&str> = merged.iter().map(|p| p.account.0.as_str()).collect();
        assert_eq!(
            accounts,
            [
                "assets:checking",
                "expenses:wages",
                "expenses:benefits",
                "expenses:payroll-tax"
            ],
            "one posting per account, in first-occurrence order"
        );
        let by_account: std::collections::HashMap<&str, i128> = merged
            .iter()
            .map(|p| (p.account.0.as_str(), cents_of(p)))
            .collect();
        assert_eq!(by_account["assets:checking"], -3639330);
        assert_eq!(by_account["expenses:wages"], 2709939 + 90443);
        assert_eq!(by_account["expenses:benefits"], 608702 + 13451);
        assert_eq!(by_account["expenses:payroll-tax"], 216795);
        let sum: i128 = merged.iter().map(cents_of).sum();
        assert_eq!(
            sum, 0,
            "the merge changes nothing about the transaction's own balance"
        );
    }

    // -----------------------------------------------------------------------
    // posting_comment: the per-line memo
    // -----------------------------------------------------------------------

    fn qb_posting(account: &str, cents: i128, memo: Option<&str>) -> QbPosting {
        QbPosting {
            memo: memo.map(str::to_string),
            ..QbPosting::new(account, Dec::new(cents, 2))
        }
    }

    #[test]
    fn the_memo_leads_the_posting_comment() {
        let posting = qb_posting(
            "2500 Deferred Revenue",
            1750000,
            Some("Recognized Zephyr Revenue"),
        );
        assert_eq!(
            posting_comment(&posting, ImportSource::QuickBooks, false),
            "Recognized Zephyr Revenue\n"
        );
    }

    #[test]
    fn the_memo_comes_before_the_tags() {
        let mut posting = qb_posting("2500 Deferred Revenue", 100, Some("Annual license"));
        posting.customer = Some("Acme".to_string());
        posting.class = Some("Enterprise".to_string());
        assert_eq!(
            posting_comment(&posting, ImportSource::QuickBooks, false),
            "Annual license, class: Enterprise, customer: Acme\n"
        );
    }

    #[test]
    fn a_blank_memo_writes_no_comment() {
        assert_eq!(
            posting_comment(
                &qb_posting("1000 Checking", 100, Some("  ")),
                ImportSource::QuickBooks,
                false
            ),
            ""
        );
        assert_eq!(
            posting_comment(
                &qb_posting("1000 Checking", 100, None),
                ImportSource::QuickBooks,
                false
            ),
            ""
        );
    }

    #[test]
    fn a_memo_is_made_journal_safe() {
        let posting = qb_posting("1000 Checking", 100, Some("Smith; Jones\nretainer"));
        assert_eq!(
            posting_comment(&posting, ImportSource::QuickBooks, false),
            "Smith, Jones retainer\n"
        );
    }

    #[test]
    fn a_memo_makes_no_tag_unless_it_is_hledger_s_own_comment() {
        let posting = qb_posting("1000 Checking", 100, Some("8841: Harbor [1/2]"));
        assert_eq!(
            posting_comment(&posting, ImportSource::Qif, false),
            "8841 : Harbor [ 1/2]\n"
        );
        let posting = qb_posting("assets:bank", 100, Some("trip: sf, date:2026-01-09"));
        assert_eq!(
            posting_comment(&posting, ImportSource::HledgerCsv, false),
            "trip: sf, date:2026-01-09\n"
        );
    }

    // -----------------------------------------------------------------------
    // per-line Name -> customer:
    // -----------------------------------------------------------------------

    #[test]
    fn every_tag_value_loses_its_commas() {
        let mut posting = qb_posting("4000 Sales", -100, Some("Smith, Jones"));
        posting.class = Some("East, North".to_string());
        posting.customer = Some("Acme, Inc.".to_string());
        posting.vendor = Some("Hooli ,LLC".to_string());
        // The memo is free text, not a tag: its comma stays.
        assert_eq!(
            posting_comment(&posting, ImportSource::QuickBooks, false),
            "Smith, Jones, class: East North, customer: Acme Inc., vendor: Hooli LLC\n"
        );
        posting.customer = None;
        posting.name = Some("Globex, Ltd.".to_string());
        assert!(
            posting_comment(&posting, ImportSource::QuickBooks, true)
                .contains("customer: Globex Ltd.,")
        );
    }

    #[test]
    fn a_name_becomes_the_customer_only_when_the_line_takes_one() {
        let mut posting = qb_posting("4000 Sales", -100, None);
        posting.name = Some("Acme; Corp".to_string());
        assert_eq!(
            posting_comment(&posting, ImportSource::QuickBooks, true),
            "customer: Acme Corp\n"
        );
        assert_eq!(
            posting_comment(&posting, ImportSource::QuickBooks, false),
            ""
        );
        // A Customer column value always wins over the Name cell.
        posting.customer = Some("Globex".to_string());
        assert_eq!(
            posting_comment(&posting, ImportSource::QuickBooks, true),
            "customer: Globex\n"
        );
    }

    #[test]
    fn customer_lines_classify_by_the_target_journals_declarations() {
        let journal = journal(
            "account income:subs      ; type: R\n\
             account liabilities:unearned  ; type: L, kpi: deferred-revenue\n\
             account liabilities:loan  ; type: L\n\
             account assets:trade-ar   ; type: A, kpi: receivable\n\
             account assets:accounts receivable  ; type: A\n\
             account assets:bank       ; type: C\n\
             account costs:payroll     ; type: X\n\
             account sales             ; type: X\n",
        );
        let lines = CustomerLines::new(&journal, &[]);
        for (account, expected) in [
            ("income:subs:smb", true),
            ("liabilities:unearned", true),
            ("assets:trade-ar", true),
            ("assets:accounts receivable", true),
            ("liabilities:loan", false),
            ("assets:bank", false),
            ("costs:payroll", false),
            // Named like revenue, declared an expense: the declaration wins.
            ("sales", false),
        ] {
            assert_eq!(lines.takes_customer(account), expected, "{account}");
        }
    }

    #[test]
    fn same_account_lines_naming_different_customers_never_merge() {
        let journal = journal(
            "account revenue:sales  ; type: R\n\
             alias 2500 Deferred Revenue = liabilities:deferred-revenue\n\
             alias 4000 Sales = revenue:sales\n\
             account liabilities:deferred-revenue  ; type: L, kpi: deferred-revenue\n\
             2026-01-01 opening\n    assets:bank  $1000.00\n    equity:opening\n",
        );
        let line = |account: &str, cents: i128, name: &str| {
            let mut posting = qb_posting(account, cents, None);
            posting.name = Some(name.to_string());
            posting
        };
        let qb_txn = QbTransaction {
            id: "77".to_string(),
            date: "2026-02-28".to_string(),
            transaction_type: "Journal Entry".to_string(),
            num: None,
            name: Some("Acme".to_string()),
            postings: vec![
                line("2500 Deferred Revenue", 10000, "Acme"),
                line("4000 Sales", -10000, "Acme"),
                line("2500 Deferred Revenue", 5000, "Globex"),
                line("4000 Sales", -5000, "Globex"),
                line("2500 Deferred Revenue", 2500, "Acme"),
                line("4000 Sales", -2500, "Acme"),
            ],
            status: ledgeline_core::qb_journal::ImportStatus::Unmarked,
        };
        let parsed = quickbooks(&qb_txn);
        let built = build_transaction(
            &journal,
            &qb_txn,
            ImportSource::QuickBooks,
            &SourceNames::of(&journal, &parsed, NameMode::Rename),
            &commodity_for(&journal),
            &CustomerLines::new(&journal, &[]),
            &[],
        )
        .expect("builds");
        let written: Vec<(&str, i128, &str)> = built
            .transaction
            .postings
            .iter()
            .map(|p| (p.account.0.as_str(), cents_of(p), p.comment.as_str()))
            .collect();
        assert_eq!(
            written,
            [
                ("liabilities:deferred-revenue", 12500, "customer: Acme\n"),
                ("revenue:sales", -12500, "customer: Acme\n"),
                ("liabilities:deferred-revenue", 5000, "customer: Globex\n"),
                ("revenue:sales", -5000, "customer: Globex\n"),
            ]
        );
    }

    /// The reported shape: one Journal Entry recognizing revenue for several
    /// customers, every line debiting the same deferred-revenue account and
    /// crediting the same sales account, with the customer named only in each
    /// line's memo. It was written as one debit and one credit, which made the
    /// per-customer split, and any later change to it, impossible to see.
    #[test]
    fn same_account_lines_with_different_memos_stay_separate_postings() {
        let journal = journal(
            "alias 2500 Deferred Revenue = liabilities:deferred-revenue\n\
             alias 4000 Sales = revenue:sales\n\
             2026-01-01 opening\n    assets:bank  $1000.00\n    equity:opening\n",
        );
        let lines = [
            ("Recognized Hoover Revenue", 3040875),
            ("Recognized Zephyr Revenue", 1750000),
            ("Attago", 910000),
        ];
        let postings = lines
            .iter()
            .flat_map(|(memo, cents)| {
                [
                    qb_posting("2500 Deferred Revenue", *cents, Some(memo)),
                    qb_posting(
                        "4000 Sales:4400 Hybrid Cloud Enterprise",
                        -cents,
                        Some(memo),
                    ),
                ]
            })
            .collect();
        let qb_txn = QbTransaction {
            id: "10972".to_string(),
            date: "2026-07-31".to_string(),
            transaction_type: "Journal Entry".to_string(),
            num: Some("598".to_string()),
            name: None,
            postings,
            status: ledgeline_core::qb_journal::ImportStatus::Unmarked,
        };
        let parsed = quickbooks(&qb_txn);
        let built = build_transaction(
            &journal,
            &qb_txn,
            ImportSource::QuickBooks,
            &SourceNames::of(&journal, &parsed, NameMode::Rename),
            &commodity_for(&journal),
            &CustomerLines::new(&journal, &[]),
            &[],
        )
        .expect("builds");
        let written: Vec<(&str, i128, &str)> = built
            .transaction
            .postings
            .iter()
            .map(|p| (p.account.0.as_str(), cents_of(p), p.comment.as_str()))
            .collect();
        assert_eq!(
            written,
            [
                (
                    "liabilities:deferred-revenue",
                    3040875,
                    "Recognized Hoover Revenue\n"
                ),
                (
                    "revenue:sales:4400 Hybrid Cloud Enterprise",
                    -3040875,
                    "Recognized Hoover Revenue\n"
                ),
                (
                    "liabilities:deferred-revenue",
                    1750000,
                    "Recognized Zephyr Revenue\n"
                ),
                (
                    "revenue:sales:4400 Hybrid Cloud Enterprise",
                    -1750000,
                    "Recognized Zephyr Revenue\n"
                ),
                ("liabilities:deferred-revenue", 910000, "Attago\n"),
                (
                    "revenue:sales:4400 Hybrid Cloud Enterprise",
                    -910000,
                    "Attago\n"
                ),
            ]
        );
    }

    #[test]
    fn same_account_lines_with_the_same_memo_still_merge() {
        let postings = vec![
            posting("expenses:benefits", "March payroll\n", 608702),
            posting("expenses:benefits", "March payroll\n", 0),
            posting("expenses:benefits", "March payroll\n", 13451),
        ];
        let merged = merged("913", postings);
        assert_eq!(merged.len(), 1);
        assert_eq!(cents_of(&merged[0]), 622153);
    }

    #[test]
    fn lines_marked_differently_stay_separate_postings() {
        let line = |cents| posting("assets:savings", "", cents);
        let cleared = |cents| Posting {
            status: Status::Cleared,
            ..line(cents)
        };
        let merged = merge_same_account_postings(
            "1",
            vec![
                (cleared(100), true),
                (cleared(200), false),
                (line(400), false),
                (cleared(800), true),
                (line(1600), false),
            ],
            |_| false,
        )
        .expect("no overflow");
        let cents: Vec<(i128, bool)> = merged
            .iter()
            .map(|(posting, reconciled)| (cents_of(posting), *reconciled))
            .collect();
        assert_eq!(cents, [(900, true), (200, false), (2000, false)]);
    }

    #[test]
    fn each_transfer_keeps_a_line_of_its_own() {
        let line = |cents| (posting("assets:savings", "", cents), false);
        let lines = vec![line(100), line(200), line(400), line(800)];
        let merged = merge_same_account_postings("1", lines, |at| at == 1 || at == 2);
        let merged = merged.expect("no overflow");
        let cents: Vec<i128> = merged
            .iter()
            .map(|(posting, _)| cents_of(posting))
            .collect();
        assert_eq!(cents, [900, 200, 400]);
    }

    #[test]
    fn every_note_and_class_of_a_line_is_written() {
        let mut posting = qb_posting("Savings", 100, Some("Roof: half"));
        posting.more_notes = vec![
            " and [1/2] ".to_string(),
            String::new(),
            "No. 88".to_string(),
        ];
        posting.class = Some("Ann".to_string());
        posting.more_classes = vec!["Lake, house".to_string()];
        assert_eq!(
            posting_comment(&posting, ImportSource::Qif, false),
            "Roof : half / and [ 1/2] / No. 88, class: Ann, class: Lake house\n"
        );
        posting.memo = None;
        assert_eq!(
            posting_comment(&posting, ImportSource::Qif, false),
            "and [ 1/2] / No. 88, class: Ann, class: Lake house\n"
        );
    }

    /// What a statement had goes with the amount it had it for.
    #[test]
    fn a_replaced_entrys_statement_tags_follow_the_amount() {
        let line = |cents, tag: Option<&str>| {
            let mut line = posting("a", "", cents);
            if let Some(name) = tag {
                line.status = Status::Cleared;
                line.tags = vec![(name.to_string(), "2026-01-31".to_string())];
            }
            line
        };
        let says = |lines: &[Posting]| -> Vec<Option<&'static str>> {
            let has = |line: &Posting, name: &str| line.comment.contains(name);
            let names = [reconcile::RECONCILED, reconcile::OUTSTANDING];
            let said = |line: &Posting| names.into_iter().find(|name| has(line, name));
            lines.iter().map(said).collect()
        };
        let existing = [
            line(-1000, Some(reconcile::RECONCILED)),
            line(-900, Some(reconcile::OUTSTANDING)),
        ];
        let kept = with_marks_of(
            &existing,
            &[line(-800, None), line(-1000, None), line(-900, None)],
        );
        assert_eq!(
            says(&kept),
            [
                None,
                Some(reconcile::RECONCILED),
                Some(reconcile::OUTSTANDING)
            ]
        );
        assert_eq!(kept[0].status, Status::Unmarked);

        // No statement had a line at its new amount. It has to say so, or it
        // would count as on the first one after its date.
        let kept = with_marks_of(&existing, &[line(-800, None), line(-900, None)]);
        assert_eq!(says(&kept), [Some(reconcile::OUTSTANDING); 2]);
    }

    #[test]
    fn a_replaced_entry_keeps_each_lines_mark() {
        let marked = |account, cents, status| Posting {
            status,
            ..posting(account, "", cents)
        };
        let existing = [
            marked("a", 1, Status::Cleared),
            marked("b", 1, Status::Pending),
            marked("a", 1, Status::Unmarked),
        ];
        let incoming = [
            marked("new", 2, Status::Cleared),
            marked("a", 2, Status::Unmarked),
            marked("a", 2, Status::Cleared),
            marked("b", 2, Status::Unmarked),
        ];
        let kept = with_marks_of(&existing, &incoming);
        let marks: Vec<Status> = kept.iter().map(|line| line.status).collect();
        assert_eq!(
            marks,
            [
                Status::Cleared,
                Status::Cleared,
                Status::Unmarked,
                Status::Pending
            ]
        );
    }
}
