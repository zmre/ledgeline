//! QuickBooks account names kept as they are, and QuickBooks' Account List
//! report, for the QuickBooks import (`qb_journal_api`).
//!
//! Three routes:
//!
//! - `POST /api/import/qb-journal/{stageId}/account-list` — raw bytes plus
//!   `X-Ledgeline-Filename`, like `POST /api/import/stage`: the Account List
//!   to hold with a staged export. A workbook is read in the sandboxed worker
//!   ([`workbook_sandbox::convert_statement`]), a CSV by the CSV reader, both
//!   under the upload's own size cap. Replaces any list held before.
//! - `DELETE` on the same path lets go of it.
//! - `POST /api/import/qb-journal/declare` — write `account` declarations: in
//!   keep mode, for QuickBooks accounts kept by name, with the type a person
//!   confirmed and (when that is the list's type) the list's tags and
//!   description; and the list's missing tags on accounts the journal already
//!   declares. In rename mode, for NEW target accounts of just-mapped
//!   QuickBooks accounts the list knows. Never an alias, and never a second
//!   declaration of an account the journal declares.
//!
//! # Where declarations go
//!
//! [`accounts::declaration_file`]: beside the nearest declared parent, else
//! in the last file that declares accounts, else in a file with no
//! transactions (a new ledger's `accounts.journal`), else the main journal;
//! never into a file outside the books' folder. Placed and rendered by the
//! accounts editor's own writer ([`JournalEditor::declare_accounts`]), in one
//! save with the tag additions, so either all of it lands or none of it does.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as AxumPath, State};
use axum::http::HeaderMap;
use axum::response::Response;
use ledgeline_core::accounts::tags::AccountChange;
use ledgeline_core::accounts::{self, AccountEdit, AccountPlan};
use ledgeline_core::convert;
use ledgeline_core::edit::{JournalEditor, LineEdit};
use ledgeline_core::model::Journal;
use ledgeline_core::qb_accounts::{
    self, AccountList, KeepPlan, NameMode, NewDeclaration, TypeSource, type_letter,
};
use ledgeline_core::qb_journal::QbJournal;
use ledgeline_core::reports::AccountType;
use ledgeline_core::source_names::{NamePlan, ORIGINAL, SourceNames};
use ledgeline_core::vault::VaultPath;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::AppState;
use crate::edit_api::{bound, json_body, lock_editor, resync_from_disk, save_and_publish};
use crate::error::{AppError, editing_disabled};
use crate::qb_journal_api::{StagedList, mode_for, parse_mode};
use crate::security::no_store_json as no_store;
use crate::workbook_sandbox;

// ===========================================================================
// Wire types
// ===========================================================================

/// One tag, as the accounts editor's wire spells it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct WireTag {
    name: String,
    value: String,
}

fn wire_tags(tags: &[(String, String)]) -> Vec<WireTag> {
    tags.iter()
        .map(|(name, value)| WireTag {
            name: name.clone(),
            value: value.clone(),
        })
        .collect()
}

/// The Account List held with a stage, and how it lines up with the export.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbAccountList {
    /// The file name it was given as.
    file_name: String,
    /// How many accounts it names.
    accounts: usize,
    /// List accounts (Journal-report spelling) the export never uses.
    unused: Vec<String>,
    /// Export accounts the list doesn't name: their types fall back to the
    /// account number and the postings.
    missing: Vec<String>,
}

/// Keep mode's plan, as the panel shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbKeep {
    /// Accounts to declare, parents first.
    accounts: Vec<WireQbKeepAccount>,
    /// Accounts the journal already declares that the list would add tags to,
    /// or disagrees with.
    declared: Vec<WireQbKeepDeclared>,
    /// How many export accounts an alias already maps.
    aliased: usize,
    /// Every export account whose name had to change to be written.
    sanitized: Vec<WireQbRenamed>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbKeepAccount {
    /// The name in the export.
    source: String,
    /// The account it is written as.
    name: String,
    /// Nothing in the export posts to it; it is a parent of one that does.
    parent_only: bool,
    /// The suggested `type:` letter, if anything suggests one.
    #[serde(rename = "type")]
    account_type: Option<&'static str>,
    /// Where the suggestion came from: `list`, `number`, `sign`, `children`.
    type_source: Option<TypeSource>,
    qb_type: Option<String>,
    detail_type: Option<String>,
    /// The tags written beside the suggested type (none when another type is
    /// picked), without those a parent declared in the same batch already
    /// gives.
    tags: Vec<WireTag>,
    /// The list's Description, as the declaration's note.
    note: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbKeepDeclared {
    source: String,
    name: String,
    add_tags: Vec<WireTag>,
    differs: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct WireQbRenamed {
    from: String,
    to: String,
}

/// What a NEW target account of a QuickBooks account would be declared with
/// in rename mode.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbListType {
    #[serde(rename = "type")]
    account_type: &'static str,
    qb_type: String,
    detail_type: Option<String>,
    tags: Vec<WireTag>,
    note: String,
}

/// `POST /api/import/qb-journal/{stageId}/account-list`'s answer.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbListStaged {
    file_name: String,
    accounts: usize,
}

/// `POST /api/import/qb-journal/declare`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireQbDeclareRequest {
    stage_id: String,
    /// `rename` or `keep`.
    mode: String,
    /// Keep: the pending accounts to declare, each with its confirmed type.
    /// Rename: the QuickBooks accounts just mapped (type ignored).
    #[serde(default)]
    accounts: Vec<WireQbDeclareAccount>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireQbDeclareAccount {
    source: String,
    #[serde(default, rename = "type")]
    account_type: Option<String>,
}

/// What a declare wrote.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireQbDeclared {
    /// Accounts declared.
    pub(crate) declared: Vec<String>,
    /// Existing declarations whose tags or note changed.
    pub(crate) tagged: Vec<String>,
    /// Accounts left alone, and why.
    pub(crate) skipped: Vec<WireQbSkipped>,
    /// The files written, by their journal handle.
    pub(crate) files: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct WireQbSkipped {
    pub(crate) account: String,
    pub(crate) reason: String,
}

// ===========================================================================
// Preview pieces
// ===========================================================================

/// How the held list lines up with `parsed`.
pub(crate) fn wire_list(parsed: &QbJournal, list: &StagedList) -> WireQbAccountList {
    let matched = qb_accounts::list_match(parsed, &list.list);
    WireQbAccountList {
        file_name: list.name.clone(),
        accounts: list.list.accounts.len(),
        unused: matched.unused,
        missing: matched.missing,
    }
}

/// Keep mode's plan on the wire, each pending account's tags shown as they
/// would be written with its suggested type.
pub(crate) fn wire_keep(journal: &Journal, plan: &KeepPlan) -> WireQbKeep {
    let suggested: Vec<NewDeclaration> = plan
        .pending
        .iter()
        .map(|account| match account.suggested {
            Some((kind, _)) => qb_accounts::keep_declaration(account, kind),
            None => NewDeclaration {
                name: account.name.clone(),
                tags: Vec::new(),
                note: account.note.clone(),
            },
        })
        .collect();
    let written = qb_accounts::without_inherited(journal, suggested);
    WireQbKeep {
        accounts: plan
            .pending
            .iter()
            .zip(written)
            .map(|(account, decl)| WireQbKeepAccount {
                source: account.source.clone(),
                name: account.name.clone(),
                parent_only: account.parent_only,
                account_type: account.suggested.map(|(kind, _)| type_letter(kind)),
                type_source: account.suggested.map(|(_, source)| source),
                qb_type: account.qb_type.clone(),
                detail_type: account.detail_type.clone(),
                tags: wire_tags(
                    &decl
                        .tags
                        .into_iter()
                        .filter(|(key, _)| key != "type")
                        .collect::<Vec<_>>(),
                ),
                note: account.note.clone(),
            })
            .collect(),
        declared: plan
            .declared
            .iter()
            .filter(|declared| !declared.add_tags.is_empty() || declared.differs.is_some())
            .map(|declared| WireQbKeepDeclared {
                source: declared.source.clone(),
                name: declared.name.clone(),
                add_tags: wire_tags(&declared.add_tags),
                differs: declared.differs.clone(),
            })
            .collect(),
        aliased: plan.aliased,
        sanitized: plan
            .sanitized
            .iter()
            .map(|(from, to)| WireQbRenamed {
                from: from.clone(),
                to: to.clone(),
            })
            .collect(),
    }
}

/// Rename mode: what a new target of each of `unmapped` would be declared
/// with, for the ones the list types.
pub(crate) fn list_types(
    unmapped: &[String],
    list: &AccountList,
) -> BTreeMap<String, WireQbListType> {
    unmapped
        .iter()
        .filter_map(|source| {
            let listed = list.find(source)?;
            let decl = qb_accounts::rename_declaration(source, listed)?;
            let (kind, tags): (Vec<_>, Vec<_>) =
                decl.tags.into_iter().partition(|(key, _)| key == "type");
            let letter = kind
                .first()
                .and_then(|(_, value)| qb_accounts::parse_type_letter(value))
                .map(type_letter)?;
            Some((
                source.clone(),
                WireQbListType {
                    account_type: letter,
                    qb_type: listed.qb_type.clone(),
                    detail_type: listed.detail_type.clone(),
                    tags: wire_tags(&tags),
                    note: decl.note,
                },
            ))
        })
        .collect()
}

// ===========================================================================
// The Account List upload
// ===========================================================================

/// `POST /api/import/qb-journal/{stageId}/account-list`.
pub(crate) async fn stage_list(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    let name = crate::import_api::bare_filename(&headers)?;
    if body.len() > crate::stage::MAX_UPLOAD_BYTES {
        return Err(AppError::BadRequest(format!(
            "this file is larger than the {} MiB import limit",
            crate::stage::MAX_UPLOAD_BYTES / (1024 * 1024)
        )));
    }
    let Json(answer) = crate::reports_api::compute(move || {
        let (_, stage) = crate::qb_journal_api::resolve_stage(&state, &stage_id)?;
        let list = read_list(&name, &body)?;
        let answer = WireQbListStaged {
            file_name: name.clone(),
            accounts: list.accounts.len(),
        };
        stage.set_account_list(Some(StagedList {
            name,
            list: Arc::new(list),
        }));
        Ok(answer)
    })
    .await?;
    Ok(no_store(answer))
}

/// `DELETE /api/import/qb-journal/{stageId}/account-list`.
pub(crate) async fn unstage_list(
    State(state): State<AppState>,
    AxumPath(stage_id): AxumPath<String>,
) -> Result<Response, AppError> {
    let Json(answer) = crate::reports_api::compute(move || {
        let (_, stage) = crate::qb_journal_api::resolve_stage(&state, &stage_id)?;
        stage.set_account_list(None);
        Ok(serde_json::json!({"removed": true}))
    })
    .await?;
    Ok(no_store(answer))
}

/// Read an Account List file: a workbook in the sandboxed worker, a CSV
/// in-process, then the list's own header and rows.
///
/// # Errors
/// `400` naming why: not a file the readers take, or no Account List in it.
pub(crate) fn read_list(name: &str, bytes: &[u8]) -> Result<AccountList, AppError> {
    let format =
        convert::detect(name, bytes).map_err(|error| AppError::BadRequest(error.to_string()))?;
    if format.is_ofx() {
        return Err(AppError::BadRequest(
            "an Account List is a workbook or a CSV, not a bank statement".to_string(),
        ));
    }
    let table = workbook_sandbox::convert_statement(format, bytes, 0)
        .map_err(|error| AppError::BadRequest(error.to_string()))?;
    qb_accounts::account_list_from_table(&table)
        .map_err(|error| AppError::BadRequest(error.to_string()))
}

// ===========================================================================
// Declaring
// ===========================================================================

/// `POST /api/import/qb-journal/declare`.
pub(crate) async fn declare(
    State(state): State<AppState>,
    payload: Result<Json<WireQbDeclareRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = crate::reports_api::compute(move || run_declare(&state, &request)).await?;
    Ok(no_store(body))
}

fn run_declare(
    state: &AppState,
    request: &WireQbDeclareRequest,
) -> Result<WireQbDeclared, AppError> {
    let (_, stage) = crate::qb_journal_api::resolve_stage(state, &request.stage_id)?;
    let requested = parse_mode(Some(&request.mode))?;
    let list = stage.account_list();
    let parsed = stage.journal();
    let snapshot = state.snapshot();
    let mode = mode_for(&parsed, &snapshot.raw, requested)?;
    match mode {
        NameMode::Keep => {
            let mut chosen = Vec::new();
            for account in &request.accounts {
                let code = account.account_type.as_deref().ok_or_else(|| {
                    AppError::BadRequest(format!("{} needs a type", clip(&account.source)))
                })?;
                let kind = qb_accounts::parse_type_letter(code).ok_or_else(|| {
                    AppError::BadRequest(format!(
                        "{:?} is not an account type: use one of A, L, E, R, X, C, V, G",
                        clip(code)
                    ))
                })?;
                chosen.push((account.source.clone(), kind));
            }
            declare_kept(
                state,
                &parsed,
                list.as_ref().map(|list| list.list.as_ref()),
                &chosen,
            )
        }
        NameMode::Rename => {
            let list = list.ok_or_else(|| {
                AppError::BadRequest(
                    "give the Account List first: in rename mode it is what new accounts are \
                     declared from"
                        .to_string(),
                )
            })?;
            let sources: Vec<String> = request
                .accounts
                .iter()
                .map(|account| account.source.clone())
                .collect();
            declare_renamed(state, &parsed, &list.list, &sources)
        }
    }
}

/// A client's string, bounded for an error body.
fn clip(value: &str) -> String {
    value.chars().take(120).collect()
}

/// What a declare would write: new declarations, tags for existing ones, and
/// what it leaves alone. Built by [`keep_batch`] or [`rename_batch`], written
/// by [`write_batch`]; the command line's `--dry-run` reports one unwritten.
#[derive(Debug, Clone, Default)]
pub(crate) struct DeclareBatch {
    pub(crate) declare: Vec<NewDeclaration>,
    /// At most one for an account.
    pub(crate) changes: Vec<AccountChange>,
    pub(crate) skipped: Vec<WireQbSkipped>,
}

impl DeclareBatch {
    /// Whether there is nothing to write.
    pub(crate) fn is_empty(&self) -> bool {
        self.declare.is_empty() && self.changes.is_empty()
    }

    /// This batch and what `plan` writes, which knows the same accounts by the
    /// names in the file.
    pub(crate) fn with_names(mut self, plan: NamePlan) -> Self {
        for decl in plan.declare {
            match self.declare.iter_mut().find(|have| have.name == decl.name) {
                // Declared with the type and tags settled for it already.
                Some(have) => {
                    let more = decl.tags.into_iter().filter(|(name, _)| name == ORIGINAL);
                    let more: Vec<_> = more.filter(|tag| !have.tags.contains(tag)).collect();
                    have.tags.extend(more);
                }
                None => self.declare.push(decl),
            }
        }
        for change in plan.changes {
            let have = self
                .changes
                .iter_mut()
                .find(|have| have.account == change.account);
            match have {
                Some(have) => {
                    let add = change.add.into_iter();
                    let add: Vec<_> = add.filter(|tag| !have.add.contains(tag)).collect();
                    have.add.extend(add);
                    have.remove.extend(change.remove);
                    have.note = change.note.or_else(|| have.note.take());
                }
                None => self.changes.push(change),
            }
        }
        self
    }
}

/// Keep mode: declare each of `chosen` (export name, confirmed type) that is
/// still pending, and add the list's missing tags to accounts already
/// declared, unless the list's type disagrees with the declared one (then it
/// is reported and left alone).
///
/// # Errors
/// `409` when a chosen account is no longer pending (the journal moved on
/// since the preview).
pub(crate) fn keep_batch(
    journal: &Journal,
    parsed: &QbJournal,
    list: Option<&AccountList>,
    chosen: &[(String, AccountType)],
) -> Result<DeclareBatch, AppError> {
    let plan = qb_accounts::keep_plan(parsed, journal, list);
    let mut batch = DeclareBatch::default();
    for (source, kind) in chosen {
        let account = plan
            .pending
            .iter()
            .find(|account| &account.source == source)
            .ok_or_else(|| {
                AppError::Conflict(format!(
                    "{} doesn't need declaring any more; preview the import again",
                    clip(source)
                ))
            })?;
        batch
            .declare
            .push(qb_accounts::keep_declaration(account, *kind));
    }
    for declared in &plan.declared {
        match &declared.differs {
            Some(why) => batch.skipped.push(WireQbSkipped {
                account: declared.name.clone(),
                reason: format!("already declared and left as written: {why}"),
            }),
            None if !declared.add_tags.is_empty() => batch.changes.push(AccountChange {
                set: declared.add_tags.clone(),
                ..AccountChange::of(&declared.name)
            }),
            None => {}
        }
    }
    batch.declare = qb_accounts::without_inherited(journal, batch.declare);
    Ok(batch)
}

/// Rename mode: for each QuickBooks account in `sources` (and every export
/// account under it, which a parent's alias also maps), declare the account
/// it is mapped to when the journal doesn't declare it yet and the list types
/// it. Accounts the journal declares are never touched.
pub(crate) fn rename_batch(
    journal: &Journal,
    parsed: &QbJournal,
    list: &AccountList,
    sources: &[String],
) -> DeclareBatch {
    let names = SourceNames::of(journal, parsed, NameMode::Rename);
    let exported = qb_accounts::export_accounts(parsed);
    let mut covered: Vec<String> = Vec::new();
    for source in sources {
        covered.push(source.clone());
        let prefix = format!("{source}:");
        covered.extend(
            exported
                .iter()
                .filter(|raw| raw.starts_with(&prefix))
                .cloned(),
        );
    }
    covered.sort();
    covered.dedup();
    let mut batch = DeclareBatch::default();
    let mut by_target: BTreeMap<String, Vec<(String, Option<NewDeclaration>)>> = BTreeMap::new();
    for source in covered {
        let Some(target) = names.resolve(&source) else {
            batch.skipped.push(WireQbSkipped {
                account: source,
                reason: "not mapped to an account yet".to_string(),
            });
            continue;
        };
        if accounts::is_declared(journal, &target) {
            continue;
        }
        let decl = list
            .find(&source)
            .and_then(|listed| qb_accounts::rename_declaration(&target, listed));
        by_target.entry(target).or_default().push((source, decl));
    }
    for (target, from) in by_target {
        let decls: Vec<&NewDeclaration> =
            from.iter().filter_map(|(_, decl)| decl.as_ref()).collect();
        match decls.as_slice() {
            [] => {}
            [first, rest @ ..] if rest.iter().all(|other| other.tags == first.tags) => {
                batch.declare.push((*first).clone());
            }
            _ => batch.skipped.push(WireQbSkipped {
                account: target,
                reason: format!(
                    "{} map to it, and the Account List gives them different types or tags",
                    from.iter()
                        .map(|(source, _)| source.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }),
        }
    }
    batch.declare = qb_accounts::without_inherited(journal, batch.declare);
    batch
}

/// [`keep_batch`], written.
fn declare_kept(
    state: &AppState,
    parsed: &QbJournal,
    list: Option<&AccountList>,
    chosen: &[(String, AccountType)],
) -> Result<WireQbDeclared, AppError> {
    let batch = keep_batch(&state.snapshot().raw, parsed, list, chosen)?;
    write_batch(state, batch)
}

/// [`rename_batch`], written.
fn declare_renamed(
    state: &AppState,
    parsed: &QbJournal,
    list: &AccountList,
    sources: &[String],
) -> Result<WireQbDeclared, AppError> {
    let batch = rename_batch(&state.snapshot().raw, parsed, list, sources);
    write_batch(state, batch)
}

/// Write `batch` in one locked edit and one save.
fn write_batch(state: &AppState, batch: DeclareBatch) -> Result<WireQbDeclared, AppError> {
    if batch.is_empty() {
        return Ok(WireQbDeclared {
            skipped: batch.skipped,
            ..WireQbDeclared::default()
        });
    }
    let mut guard = lock_editor(state)?;
    match apply_declarations(bound(&mut guard)?, batch) {
        Ok(answer) => {
            if !answer.files.is_empty() {
                save_and_publish(state, &mut guard)?;
            }
            Ok(answer)
        }
        Err(error) => {
            resync_from_disk(state, &mut guard)?;
            Err(error)
        }
    }
}

/// Make `batch`'s changes in memory: the edit half of [`write_batch`], and of
/// an import's one save. Its skips are carried into the answer.
///
/// # Errors
/// What the accounts editor refuses. The editor may hold part of the batch
/// then, so the caller must drop what it holds.
pub(crate) fn apply_declarations(
    editor: &mut JournalEditor,
    batch: DeclareBatch,
) -> Result<WireQbDeclared, AppError> {
    let mut answer = WireQbDeclared {
        skipped: batch.skipped,
        ..WireQbDeclared::default()
    };
    if batch.declare.is_empty() && batch.changes.is_empty() {
        return Ok(answer);
    }
    let journal = Arc::clone(editor.journal());

    // Changes first, on the lines as read: they never move a line.
    let mut edits_by_file: Vec<(VaultPath, Vec<LineEdit>)> = Vec::new();
    for change in &batch.changes {
        let name = &change.account;
        let edits = change_edits(editor, &journal, change)?;
        answer.skipped.extend(edits.left_alone);
        if edits.edits.is_empty() {
            continue;
        }
        answer.tagged.push(name.clone());
        for (path, edits) in edits.edits {
            answer
                .files
                .push(crate::qb_journal_api::journal_handle(&journal, &path.0));
            match edits_by_file.iter_mut().find(|(at, _)| *at == path.1) {
                Some((_, list)) => list.extend(edits),
                None => edits_by_file.push((path.1, edits)),
            }
        }
    }
    for (path, edits) in &edits_by_file {
        editor.edit_lines(path, edits)?;
    }

    // Then the new declarations, grouped by the file each goes into. A name
    // declared since the plan was made is left alone, not declared twice.
    let declare: Vec<NewDeclaration> = batch
        .declare
        .into_iter()
        .filter(|decl| !accounts::is_declared(&journal, &decl.name))
        .collect();
    let mut by_file: Vec<(VaultPath, Vec<AccountEdit>)> = Vec::new();
    for decl in qb_accounts::without_inherited(&journal, declare) {
        let key = accounts::declaration_file(editor.journal(), &decl.name, |key| {
            inside(editor, key).is_some()
        })
        .or_else(|| journal.source_files.first().cloned())
        .ok_or_else(|| AppError::Internal("the journal has no files".to_string()))?;
        let path = editor
            .source_path(&key)
            .ok_or_else(|| AppError::Internal("a journal file has no place".to_string()))?;
        answer
            .files
            .push(crate::qb_journal_api::journal_handle(&journal, &key));
        answer.declared.push(decl.name.clone());
        let edit = AccountEdit::Declare {
            name: decl.name,
            tags: decl.tags,
            note: decl.note,
        };
        match by_file.iter_mut().find(|(at, _)| *at == path) {
            Some((_, list)) => list.push(edit),
            None => by_file.push((path, vec![edit])),
        }
    }
    for (path, edits) in by_file {
        editor.declare_accounts(&path, &AccountPlan { edits })?;
    }
    // An `alias` of the journal's own can rename what a new line declares.
    if let Some(name) = answer
        .declared
        .iter()
        .find(|name| !accounts::is_declared(editor.journal(), name))
    {
        return Err(AppError::BadRequest(format!(
            "an alias in the journal renames {}, so it can't be declared there; choose the \
             account the alias gives, or change the alias",
            clip(name)
        )));
    }
    answer.files.sort();
    answer.files.dedup();
    Ok(answer)
}

/// [`change_edits`]'s result.
struct ChangeEdits {
    /// By file: the parse's name for it, and its place.
    edits: Vec<((PathBuf, VaultPath), Vec<LineEdit>)>,
    left_alone: Option<WireQbSkipped>,
}

/// The line edits that make `change`: what it adds goes on the account's first
/// declaration, and what it takes off comes off any of them.
fn change_edits(
    editor: &mut JournalEditor,
    journal: &Journal,
    change: &AccountChange,
) -> Result<ChangeEdits, AppError> {
    let mut found = ChangeEdits {
        edits: Vec::new(),
        left_alone: None,
    };
    let Some(decl) = journal
        .accounts
        .iter()
        .find(|decl| decl.name.0 == change.account)
    else {
        return Ok(found);
    };
    for (at, directive) in decl.directives().enumerate() {
        let change = if at == 0 {
            change.clone()
        } else {
            AccountChange {
                remove: change.remove.clone(),
                ..AccountChange::of(&change.account)
            }
        };
        if change.is_empty() {
            continue;
        }
        let Some(path) = inside(editor, &directive.source_file) else {
            found.left_alone = Some(WireQbSkipped {
                account: change.account,
                reason: "declared in a file outside the books' folder, so left as written"
                    .to_string(),
            });
            continue;
        };
        let text = editor.source_text(&path)?;
        let line = directive.position.line as usize;
        let edits = accounts::tags::directive_change_edits(&text, line, &change);
        if !edits.is_empty() {
            found
                .edits
                .push(((directive.source_file.clone(), path), edits));
        }
    }
    Ok(found)
}

/// The vault path of source key `key` when it is a journal file inside the
/// books' folder: the only files an import writes declarations into.
pub(crate) fn inside(editor: &JournalEditor, key: &std::path::Path) -> Option<VaultPath> {
    editor
        .source_path(key)
        .filter(|path| !editor.is_outside_folder(path))
}
