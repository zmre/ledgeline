//! What a mapping screen asks about a staged whole-book export, besides its
//! preview (`qb_journal_api`):
//!
//! - `POST /api/import/qb-journal/{stageId}/preview`: the preview as it is with
//!   the user's answers so far.
//! - `GET …/{stageId}/examples?name=`: a few entries that use one name.
//! - `POST …/{stageId}/entries`: the entries as review rows, a page at a time.
//! - `POST …/{stageId}/similar`: the new entries that look like ones the journal
//!   has from elsewhere.
//! - `POST …/{stageId}/details`: what the entries the journal holds already are
//!   missing of what the file says, a page at a time.
//! - `GET …/{stageId}/problems`: the records that can't be read, a page at a
//!   time.
//! - `PUT …/{stageId}`: the same file read again, after the user corrected it.
//!
//! None of them writes to the journal. The shapes are in
//! `docs/development/imports-internals.md`, each with an example.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use ledgeline_core::edit::render_dec;
use ledgeline_core::import::details::{Found, Listed};
use ledgeline_core::import::sources::{self, Example, SourceGroup, SourceUse};
use ledgeline_core::model::Journal;
use ledgeline_core::qb_import;
use ledgeline_core::qb_journal::{QbJournal, SourceAccountKind, SourceRole};
use ledgeline_core::reimport;
use ledgeline_core::review::is_unknown;
use ledgeline_core::source_names::AnsweredBy;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::AppState;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::import_api::{self, export_noun};
use crate::import_details::{self, WireFoundAccount};
use crate::import_fixes::{ProblemIds, WireFix, WireProblems};
use crate::import_marks::{self, money};
use crate::import_review::{StagedPlace, WireStagedTxn, wire_txns};
use crate::import_similar::{self, WireSimilar};
use crate::qb_journal_api::{
    self as book, Classified, ClassifiedExport, Naming, PreviewAsk, StagedFile, UpdateScope,
    WireQbChoice, parse_mode, reported, resolve_stage,
};
use crate::redact::Redactor;
use crate::reports_api::compute;
use crate::security::no_store_json as no_store;
use crate::stage;

/// How many entries or problems a page holds when the request doesn't say.
const DEFAULT_PAGE: usize = 200;

/// The most a page may hold.
const MAX_PAGE: usize = 1_000;

// ===========================================================================
// Names
// ===========================================================================

/// One name of the export.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireSource {
    name: String,
    role: Option<SourceRole>,
    kind: Option<SourceAccountKind>,
    /// Which part of the screen it belongs in.
    group: SourceGroup,
    /// Why to ask about it; `null` when it needs no look.
    check: Option<WireCheck>,
    description: Option<String>,
    entries: usize,
    first_date: String,
    last_date: String,
    /// What its lines add up to, a plain number. `null` when that is too large.
    total: Option<String>,
    /// The journal account it is, or is suggested to be.
    account: Option<String>,
    /// What says so. `null` when `account` is only a suggestion.
    answered_by: Option<AnsweredBy>,
    /// The balance the file itself gives it, from its last statement.
    statement: Option<WireStatement>,
}

#[derive(Serialize)]
struct WireStatement {
    date: String,
    /// As the journal writes amounts.
    balance: String,
}

#[derive(Serialize)]
struct WireCheck {
    reason: &'static str,
    message: String,
}

pub(crate) fn wire_source(
    used: SourceUse<'_>,
    parsed: &QbJournal,
    journal: &Journal,
    redactor: &Redactor,
) -> WireSource {
    let stated = parsed
        .sources
        .get(used.name)
        .and_then(|s| s.stated.as_ref());
    WireSource {
        statement: stated.map(|stated| WireStatement {
            date: stated.date.clone(),
            balance: money(journal, &book::commodity_for(journal), stated.amount),
        }),
        // Whole: it is the key of the answer the client sends back.
        name: used.name.to_string(),
        role: used.role,
        kind: used.kind,
        group: used.group,
        check: used.check.map(|check| WireCheck {
            reason: check.code(),
            message: check.message(),
        }),
        description: used.description.map(|text| reported(redactor, text)),
        entries: used.entries,
        first_date: used.first_date.to_string(),
        last_date: used.last_date.to_string(),
        total: used.total.map(|total| render_dec(total, '.')),
        account: used.account,
        answered_by: used.answered_by,
    }
}

// ===========================================================================
// The preview, with answers
// ===========================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WirePreviewRequest {
    #[serde(default)]
    mode: Option<String>,
    /// As in a commit, but a name may have a `kind` and no `account` yet.
    #[serde(default)]
    mapping: BTreeMap<String, WireQbChoice>,
    /// As in a commit.
    #[serde(default)]
    fixes: Vec<WireFix>,
    /// Count each suggestion not answered yet as the answer, so that
    /// `idMatches`, `review`, `reconciled` and `arrival` say what importing
    /// now would do. `sources` still tells suggestions from answers.
    #[serde(default)]
    suggested: bool,
}

/// `POST /api/import/qb-journal/{stageId}/preview`.
pub(crate) async fn preview(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    payload: Result<Json<WirePreviewRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let Json(body) = compute(move || {
        let ask = PreviewAsk {
            mode: parse_mode(request.mode.as_deref())?,
            mapping: request.mapping,
            fixes: request.fixes,
            suggested: request.suggested,
        };
        book::run_preview_with(&state, &stage_id, &ask)
    })
    .await?;
    Ok(no_store(body))
}

// ===========================================================================
// Entries
// ===========================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireEntriesRequest {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    mapping: BTreeMap<String, WireQbChoice>,
    #[serde(default)]
    fixes: Vec<WireFix>,
    #[serde(default)]
    show: Show,
    /// Only these entries, by id.
    #[serde(default)]
    ids: Option<BTreeSet<String>>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

/// Which entries to list.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Show {
    #[default]
    All,
    /// Those whose category is unknown.
    Unknown,
    /// Those the import adds: not what the journal has already, nor what is
    /// probably the same as something it has.
    Added,
}

#[derive(Serialize)]
struct WireEntries {
    /// How many there are, on every page.
    total: usize,
    entries: Vec<WireStagedTxn>,
}

/// `POST /api/import/qb-journal/{stageId}/entries`.
pub(crate) async fn entries(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    payload: Result<Json<WireEntriesRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let limit = page_size(request.limit)?;
    let Json(body) = compute(move || run_entries(&state, &stage_id, &request, limit)).await?;
    Ok(no_store(body))
}

fn page_size(asked: Option<usize>) -> Result<usize, AppError> {
    match asked {
        None => Ok(DEFAULT_PAGE),
        Some(limit) if (1..=MAX_PAGE).contains(&limit) => Ok(limit),
        Some(_) => Err(AppError::BadRequest(format!(
            "limit must be from 1 to {MAX_PAGE}"
        ))),
    }
}

fn run_entries(
    state: &AppState,
    stage_id: &str,
    request: &WireEntriesRequest,
    limit: usize,
) -> Result<WireEntries, AppError> {
    let (_, stage) = resolve_stage(state, stage_id)?;
    let (parsed, _) = stage.journal_with(&request.fixes, &state.snapshot().raw)?;
    let list = stage.account_list();
    let mode = parse_mode(request.mode.as_deref())?;
    let answers = book::answers_of(&parsed, &state.snapshot().raw, &request.mapping)?;
    let naming = Naming::answered(answers.mapping, list.as_ref());
    let ClassifiedExport {
        snapshot,
        mut built,
        known,
        ..
    } = book::classify_parsed(state, &parsed, mode, &naming)?;
    if matches!(request.show, Show::Added) {
        let found = import_similar::find(&snapshot, parsed.source, &built, &known);
        import_similar::mark_all(&snapshot.raw, &mut built, &found);
    }
    let view = snapshot.review_view();
    let wanted: Vec<(usize, &Classified)> = built
        .iter()
        .enumerate()
        .filter(|(_, row)| match request.show {
            Show::All => true,
            Show::Unknown => is_unknown(&row.transaction, &view.classes),
            Show::Added => row.is_added(),
        })
        .filter(|(_, row)| request.ids.as_ref().is_none_or(|ids| ids.contains(&row.id)))
        .collect();
    let page: Vec<(usize, &Classified)> = wanted
        .iter()
        .skip(request.offset)
        .take(limit)
        .copied()
        .collect();
    let staged = book::staged_text(page.iter().map(|(_, row)| *row))?;
    let entries = wire_txns(&view, &staged, None, |at| {
        let (position, row) = page[at];
        let classification = book::classification_word(&row.classification);
        let marked = row.flags.contains(&Some(true));
        StagedPlace::Qb(position, row.id.clone(), classification, marked)
    });
    Ok(WireEntries {
        total: wanted.len(),
        entries,
    })
}

// ===========================================================================
// Missing details
// ===========================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireDetailsRequest {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    mapping: BTreeMap<String, WireQbChoice>,
    #[serde(default)]
    fixes: Vec<WireFix>,
    /// List the entries that don't get something, because something else is
    /// there, instead of those that do.
    #[serde(default)]
    kept: bool,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Serialize)]
struct WireDetails {
    /// How many entries there are, on every page.
    total: usize,
    entries: Vec<Listed>,
    /// Every account that gets something, on every page.
    accounts: Vec<WireFoundAccount>,
}

/// `POST /api/import/qb-journal/{stageId}/details`.
pub(crate) async fn details(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    payload: Result<Json<WireDetailsRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let limit = page_size(request.limit)?;
    let Json(body) = compute(move || run_details(&state, &stage_id, &request, limit)).await?;
    Ok(no_store(body))
}

fn run_details(
    state: &AppState,
    stage_id: &str,
    request: &WireDetailsRequest,
    limit: usize,
) -> Result<WireDetails, AppError> {
    let (_, stage) = resolve_stage(state, stage_id)?;
    let (parsed, _) = stage.journal_with(&request.fixes, &state.snapshot().raw)?;
    let list = stage.account_list();
    let mode = parse_mode(request.mode.as_deref())?;
    let answers = book::answers_of(&parsed, &state.snapshot().raw, &request.mapping)?;
    let naming = Naming::answered(answers.mapping, list.as_ref());
    let ClassifiedExport {
        snapshot,
        mut built,
        known,
        mode,
        ..
    } = book::classify_parsed(state, &parsed, mode, &naming)?;
    let journal = &snapshot.raw;
    // As the preview counts them.
    let found = import_similar::find(&snapshot, parsed.source, &built, &known);
    import_similar::mark_all(journal, &mut built, &found);
    let index = reimport::build_index(journal, reimport::ID_TAG);
    let (_, planned) = import_marks::plan(
        journal,
        &index,
        &built,
        &UpdateScope::None,
        true,
        None,
        &import_marks::editable_from(&snapshot),
        &BTreeSet::new(),
    )?;
    let redactor = Redactor::for_journal(journal);
    let wanted: Vec<&Found> = planned
        .found
        .iter()
        .filter(|entry| {
            if request.kept {
                !entry.missing.kept.is_empty()
            } else {
                entry.is_filled()
            }
        })
        .collect();
    let page = wanted.iter().skip(request.offset).take(limit);
    Ok(WireDetails {
        total: wanted.len(),
        entries: page
            .filter_map(|entry| import_details::wire_entry(journal, entry, &redactor))
            .collect(),
        accounts: naming
            .missing(journal, &parsed, mode, &import_marks::in_folder(&snapshot))
            .iter()
            .map(|change| import_details::wire_account(change, &redactor))
            .collect(),
    })
}

// ===========================================================================
// Probably the same
// ===========================================================================

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireSimilarRequest {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    mapping: BTreeMap<String, WireQbChoice>,
    #[serde(default)]
    fixes: Vec<WireFix>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Serialize)]
struct WireSimilarPage {
    /// How many there are, on every page.
    total: usize,
    entries: Vec<WireSimilar>,
}

/// `POST /api/import/qb-journal/{stageId}/similar`.
pub(crate) async fn similar(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    payload: Result<Json<WireSimilarRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    let limit = page_size(request.limit)?;
    let Json(body) = compute(move || run_similar(&state, &stage_id, &request, limit)).await?;
    Ok(no_store(body))
}

fn run_similar(
    state: &AppState,
    stage_id: &str,
    request: &WireSimilarRequest,
    limit: usize,
) -> Result<WireSimilarPage, AppError> {
    let (_, stage) = resolve_stage(state, stage_id)?;
    let (parsed, _) = stage.journal_with(&request.fixes, &state.snapshot().raw)?;
    let list = stage.account_list();
    let mode = parse_mode(request.mode.as_deref())?;
    let answers = book::answers_of(&parsed, &state.snapshot().raw, &request.mapping)?;
    let naming = Naming::answered(answers.mapping, list.as_ref());
    let ClassifiedExport {
        snapshot,
        built,
        known,
        ..
    } = book::classify_parsed(state, &parsed, mode, &naming)?;
    let found = import_similar::find(&snapshot, parsed.source, &built, &known);
    let redactor = Redactor::for_journal(&snapshot.raw);
    let page = found.iter().skip(request.offset).take(limit);
    Ok(WireSimilarPage {
        total: found.len(),
        entries: page
            .map(|pair| import_similar::wire(&snapshot.raw, &built, pair, &redactor))
            .collect(),
    })
}

// ===========================================================================
// Examples
// ===========================================================================

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExamplesQuery {
    name: String,
}

#[derive(Serialize)]
struct WireExamples {
    name: String,
    /// Newest first.
    examples: Vec<WireExample>,
}

/// One entry, with the amount it puts on the name asked about.
#[derive(Serialize)]
struct WireExample {
    date: String,
    payee: String,
    /// What the file says about the line, when that isn't the payee.
    memo: Option<String>,
    /// A check or reference number.
    number: Option<String>,
    amount: Option<String>,
    /// The other names in the entry, as the file has them.
    others: Vec<String>,
}

/// `GET /api/import/qb-journal/{stageId}/examples?name=`.
pub(crate) async fn examples(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    Query(query): Query<ExamplesQuery>,
) -> Result<Response, AppError> {
    let Json(body) = compute(move || run_examples(&state, &stage_id, query.name)).await?;
    Ok(no_store(body))
}

fn run_examples(state: &AppState, stage_id: &str, name: String) -> Result<WireExamples, AppError> {
    let (_, stage) = resolve_stage(state, stage_id)?;
    let parsed = stage.journal();
    let redactor = Redactor::for_journal(&state.snapshot().raw);
    let examples: Vec<WireExample> = sources::examples(&parsed, &name)
        .iter()
        .map(|example| wire_example(example, &name, &redactor))
        .collect();
    if examples.is_empty() {
        return Err(AppError::BadRequest(format!(
            "{:?} is not a name in this {}",
            book::clip(&name),
            export_noun(parsed.source)
        )));
    }
    Ok(WireExamples { name, examples })
}

fn wire_example(example: &Example<'_>, name: &str, redactor: &Redactor) -> WireExample {
    let entry = example.entry;
    let payee = qb_import::description_for(entry);
    let (own, other): (Vec<_>, Vec<_>) = entry
        .postings
        .iter()
        .partition(|posting| posting.account == name);
    let memo = own
        .into_iter()
        .chain(other)
        .filter_map(|posting| posting.memo.as_deref())
        .map(str::trim)
        .find(|memo| !memo.is_empty() && *memo != payee);
    WireExample {
        date: entry.date.clone(),
        memo: memo.map(|memo| reported(redactor, memo)),
        number: entry.num.as_deref().map(|num| reported(redactor, num)),
        payee: reported(redactor, &payee),
        amount: example.amount.map(|amount| render_dec(amount, '.')),
        others: example
            .others
            .iter()
            .map(|&name| name.to_string())
            .collect(),
    }
}

// ===========================================================================
// Problems
// ===========================================================================

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProblemsQuery {
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /api/import/qb-journal/{stageId}/problems`.
pub(crate) async fn problems(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    Query(query): Query<ProblemsQuery>,
) -> Result<Response, AppError> {
    let limit = page_size(query.limit)?;
    let Json(body) = compute(move || {
        let (_, stage) = resolve_stage(&state, &stage_id)?;
        let redactor = Redactor::for_journal(&state.snapshot().raw);
        let parsed = stage.journal();
        Ok(WireProblems::page(
            &parsed,
            &ProblemIds::of(&parsed),
            &redactor,
            query.offset,
            limit,
        ))
    })
    .await?;
    Ok(no_store(body))
}

// ===========================================================================
// Reading the file again
// ===========================================================================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireReread {
    stage_id: String,
    /// The stage response's `format`, which it can't change.
    format: &'static str,
    transaction_count: usize,
    problem_count: usize,
}

/// `PUT /api/import/qb-journal/{stageId}`: the file's bytes, and its name in
/// `X-Ledgeline-Filename`, as for the upload that staged it.
pub(crate) async fn reread(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    let name = import_api::bare_filename(&headers)?;
    if body.len() > stage::MAX_UPLOAD_BYTES {
        return Err(AppError::BadRequest(format!(
            "this file is larger than the {} MiB import limit",
            stage::MAX_UPLOAD_BYTES / (1024 * 1024)
        )));
    }
    let Json(answer) = compute(move || run_reread(&state, &stage_id, &name, &body)).await?;
    Ok(no_store(answer))
}

fn run_reread(
    state: &AppState,
    stage_id: &str,
    name: &str,
    bytes: &[u8],
) -> Result<WireReread, AppError> {
    let (id, stage) = resolve_stage(state, stage_id)?;
    let held = stage.journal().source;
    let parsed = match import_api::detect_book(state, name, bytes) {
        Some(parsed) => parsed?,
        None => return Err(another_file(name, held)),
    };
    if parsed.source != held {
        return Err(another_file(name, held));
    }
    let answer = WireReread {
        stage_id: id,
        format: parsed.source.stage_format(),
        transaction_count: parsed.transactions.len(),
        problem_count: parsed.problems.len(),
    };
    let file = StagedFile::of(name, bytes, &parsed);
    stage.set_journal(parsed, file);
    Ok(answer)
}

fn another_file(name: &str, held: ledgeline_core::qb_journal::ImportSource) -> AppError {
    AppError::BadRequest(format!(
        "{:?} is not a {}, which this import was started from; choose that file again, or start \
         a new import with this one",
        book::clip(name),
        export_noun(held)
    ))
}
