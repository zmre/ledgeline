//! The HTTP surface for the **account list editor** — `GET /api/accounts`,
//! `PUT /api/accounts/{*journalId}`, `PUT /api/accounts` (one save across
//! several files, all or nothing), `POST /api/accounts/rename` and
//! `POST /api/accounts/file`.
//!
//! An `account` declaration is the chart-of-accounts entry this module
//! presents and edits: its `type:`/`bsgroup:`/`holdings:`/`valuation:`/any
//! other tags, and a free-text note. See [`ledgeline_core::accounts`] for why
//! the document model needs no lock the way [`ledgeline_core::aliases`] does.
//!
//! # Why this is its own route family
//!
//! Same reasoning as `alias_api`'s: an `account` declaration lives IN the
//! journal itself, so there is no scan and no discovery set — the only files
//! this module opens are ones the parser already read, named by the same
//! `journalId` handles `alias_api`/`budget_api` use.
//!
//! # The write path
//!
//! Identical five layers to `alias_api`'s: the handle resolves by exact
//! membership in [`journals::targets`], never by path arithmetic; the
//! revision is a [`Fingerprint`] over the file's raw bytes, checked on read
//! and again immediately before the write; the rewrite is
//! [`AccountDoc::apply`], a span splice; [`AccountDoc::verify`] must agree,
//! and then the whole journal is re-parsed with the edited text in memory
//! through the journal's vault (`JournalLocation::reparse`); one
//! `Vault::replace` (on the desktop `pinned::replace`), pinned to the identity
//! and bytes read, the last statement that can have an effect.
//!
//! # Creating `accounts.journal`
//!
//! `POST /api/accounts/file` is `budget_api`'s `create_file` for this
//! construct: the new file is written FIRST, the `include` line SECOND (an
//! `include` naming a file that is not there is a journal that does not
//! parse, so a failed second write leaves only an unreferenced file, never a
//! broken journal), and both are proved by a whole-journal re-parse before
//! either lands.
//!
//! # No absolute path is ever echoed
//!
//! Same rule as everywhere else in this crate. Errors quote the caller's own
//! `journalId`; a whole-journal parse failure is reported without hledger's or
//! our own diagnostic text, because `ParseError::Located` names the file it
//! was reading and that name is not the caller's to have.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use ledgeline_core::accounts::overview::{AccountOverview, overview};
use ledgeline_core::accounts::rename::{RenameError, RenameSummary, base_token, rename_account};
use ledgeline_core::accounts::{AccountDoc, AccountEdit, AccountError, AccountLine, AccountPlan};
use ledgeline_core::edit::Fingerprint;
use ledgeline_core::journals;
use ledgeline_core::model::Journal;
use ledgeline_core::vault::{Revision, VaultError, VaultPath};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

use crate::AppState;
use crate::accrual_api::server_today;
use crate::edit_api::{bound, json_body, lock_editor, redacted, save_and_publish};
use crate::error::{AppError, editing_disabled};
use crate::location::JournalLocation;
use crate::reports_api::compute;
use crate::security::no_store_json as no_store;

/// How many changes one `PUT` may name. A bound on the request, not on the
/// user: the same number `alias_api`/`rules_api` use.
const MAX_EDITS: usize = 200;

/// How many files one bulk `PUT /api/accounts` may name.
const MAX_FILES: usize = 50;

/// Longest accepted `journalId`, in bytes, and how many components it may
/// have. The same numbers every other API module in this crate uses.
const MAX_ID_BYTES: usize = 1024;
/// See [`MAX_ID_BYTES`].
const MAX_ID_COMPONENTS: usize = 9;

// The file a first account declaration is offered a home in, when nothing
// declares one yet. A NAME, chosen by us, for a file that does not exist —
// the one situation where `journals.rs`'s "no filename is ever inspected"
// rule does not apply, per `budget_api`'s identical `BUDGET_FILE`. Shared
// with the File → New wizard (`new_ledger`), and so is the header a new
// one starts with: a comment and nothing else, the same reasoning
// `budget_api::BUDGET_FILE_HEADER` gives.
use ledgeline_core::new_ledger::{ACCOUNTS_FILE, ACCOUNTS_FILE_HEADER};

// ===========================================================================
// Wire types
// ===========================================================================

/// `GET /api/accounts` — every account the open journal declares.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireAccounts {
    /// `false` means no journal is bound to an editor, so the screen is
    /// read-only and says why.
    editable: bool,
    /// Whether `POST /api/accounts/file` would succeed. Drives the "create
    /// one" button, so the UI never offers a button that would `409`.
    can_create_file: bool,
    /// The name that button would create, so the UI can say it out loud.
    create_file_name: &'static str,
    /// The journal files that declare an account, plus the root journal —
    /// which is always offered, even with none, because it is where a first
    /// declaration goes.
    files: Vec<WireAccountFile>,
    /// Every account the journal knows — posted to, declared, or an implied
    /// parent — with what the editor shows before it is opened (plan 57 R5).
    accounts: Vec<WireAccountInfo>,
}

/// One account's overview ([`ledgeline_core::accounts::overview`]).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireAccountInfo {
    name: String,
    /// The effective type's letter (`A L E R X C V G`), or `null`.
    #[serde(rename = "type")]
    account_type: Option<&'static str>,
    /// `own`, `inherited`, `name`, `children` or `none`.
    type_source: &'static str,
    /// The declaring ancestor, when inherited.
    type_from: Option<String>,
    postings: usize,
    first: Option<String>,
    last: Option<String>,
    figure: Option<WireFigure>,
    spark: Option<Vec<f64>>,
    /// `line` or `bar`.
    spark_kind: &'static str,
    virtual_only: bool,
    all_ones: bool,
    assertions: bool,
    time_source: bool,
    commodities: Vec<String>,
    invoice_tagged: bool,
    bill_tagged: bool,
    net_zero: bool,
    closed: Option<String>,
    recent_tags: Vec<WireTagCount>,
    goal: Option<String>,
}

/// The summary figure: `Balance`, `This year` or `This month`.
#[derive(Serialize)]
pub(crate) struct WireFigure {
    label: &'static str,
    value: String,
}

/// A tag name and how many recent postings carry it.
#[derive(Serialize)]
pub(crate) struct WireTagCount {
    name: String,
    count: usize,
}

impl From<AccountOverview> for WireAccountInfo {
    fn from(account: AccountOverview) -> Self {
        Self {
            name: account.name,
            account_type: account.type_code,
            type_source: account.type_source.code(),
            type_from: account.type_from,
            postings: account.postings,
            first: account.first,
            last: account.last,
            figure: account.figure.map(|figure| WireFigure {
                label: figure.label,
                value: figure.value,
            }),
            spark: account.spark,
            spark_kind: account.spark_kind.code(),
            virtual_only: account.virtual_only,
            all_ones: account.all_ones,
            assertions: account.assertions,
            time_source: account.time_source,
            commodities: account.commodities,
            invoice_tagged: account.invoice_tagged,
            bill_tagged: account.bill_tagged,
            net_zero: account.net_zero,
            closed: account.closed,
            recent_tags: account
                .recent_tags
                .into_iter()
                .map(|(name, count)| WireTagCount { name, count })
                .collect(),
            goal: account.goal,
        }
    }
}

/// `GET /api/accounts`'s query: the client's date, for "this year" and "this
/// month" (the server's own when absent).
#[derive(Deserialize)]
pub(crate) struct ListQuery {
    today: Option<String>,
}

/// One journal file's `account` declarations.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireAccountFile {
    /// The file's handle: its path relative to the include root, forward
    /// slashes. Never an absolute path.
    journal_id: String,
    /// The file's own name, for display.
    label: String,
    /// A fingerprint of the file's raw bytes. Echo it back in a `PUT` to
    /// prove the edit is against these bytes.
    revision: String,
    /// A regular file inside the include root; `false` means this file can be
    /// listed but not written.
    writable: bool,
    /// This file's account declarations, in file order.
    accounts: Vec<WireAccount>,
}

/// One `account` declaration.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireAccount {
    /// The file this line is in.
    journal_id: String,
    /// 0-based position among that file's account lines — the handle a `PUT`
    /// names. A parse index, not a durable id; the revision is what makes
    /// that safe.
    index: usize,
    /// 1-based line number in that file.
    line: u32,
    /// The declared account name.
    name: String,
    /// Its tags, in the order the comment writes them.
    tags: Vec<WireTag>,
    /// The comment's free-text note, or empty.
    note: String,
}

/// One tag.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireTag {
    /// The tag name, e.g. `type`.
    name: String,
    /// The tag value, e.g. `A`. May be empty (a marker tag).
    value: String,
}

/// `PUT /api/accounts/{*journalId}`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireSaveAccounts {
    /// The revision this edit was planned against.
    revision: String,
    /// The changes. Unlike a rules-file save, omission is not itself a
    /// delete — removing a declaration takes an explicit `delete` edit
    /// naming the line, so a client that sends one edit changes one line.
    edits: Vec<WireAccountEdit>,
}

/// One change. `kind` is the tag, so an unknown one is a `400` rather than a
/// silently different edit.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub(crate) enum WireAccountEdit {
    /// Rewrite one line's tags and note.
    Replace {
        /// Which line, by [`WireAccount::index`].
        index: usize,
        /// The new tags.
        tags: Vec<WireTag>,
        /// The new note.
        note: String,
    },
    /// Declare a previously-undeclared account.
    Declare {
        /// The account name to declare.
        name: String,
        /// Its initial tags.
        tags: Vec<WireTag>,
        /// Its initial note.
        note: String,
    },
    /// Remove one declaration. Only the chart-of-accounts entry — see
    /// [`ledgeline_core::accounts::AccountEdit::Delete`].
    Delete {
        /// Which line, by [`WireAccount::index`].
        index: usize,
    },
}

/// `PUT /api/accounts` — several files' edits, saved all or nothing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireSaveMany {
    files: Vec<WireFileEdits>,
}

/// One file's part of a bulk save.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireFileEdits {
    journal_id: String,
    revision: String,
    edits: Vec<WireAccountEdit>,
}

/// What a bulk save wrote: each named file at its new revision.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireSavedMany {
    files: Vec<WireAccountFile>,
}

/// `POST /api/accounts/rename`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireRename {
    from: String,
    to: String,
    /// The preview's `base`; required to apply.
    #[serde(default)]
    base: Option<String>,
    /// `false` previews, `true` writes.
    #[serde(default)]
    apply: bool,
}

/// A rename's preview, or what an applied one wrote.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireRenamed {
    from: String,
    to: String,
    transactions: usize,
    postings: usize,
    declarations: usize,
    added: usize,
    files: Vec<WireRenamedFile>,
    left_behind: usize,
    merge: bool,
    /// Changed files outside the books' folder, by `journalId`: the rename
    /// writes through to them, as any edit of yours does.
    outside_files: Vec<String>,
    /// The books as previewed (or, applied, as written). Echo it to apply.
    base: String,
}

/// One file a rename changes.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireRenamedFile {
    journal_id: String,
    label: String,
    /// Transactions and directive lines changed in it.
    changes: usize,
}

/// `POST /api/accounts/file` — what was created.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireCreatedFile {
    /// The new file's handle, ready to be used as a `PUT` target.
    journal_id: String,
    /// The file's own name, for display.
    label: String,
    /// The `include` line that was appended to the main journal, verbatim.
    included_as: String,
    /// The main journal's own handle, so the client can show where the
    /// `include` landed.
    main_journal_id: String,
}

// ===========================================================================
// Handlers
// ===========================================================================

/// `GET /api/accounts` — every account the open journal declares, and an
/// overview of every account it knows.
pub(crate) async fn index(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    let today = match query.today {
        Some(today) if ledgeline_core::accrual::is_iso_date(&today) => today,
        Some(_) => {
            return Err(AppError::BadRequest(
                "today must be a date written YYYY-MM-DD".to_string(),
            ));
        }
        None => server_today(),
    };
    let editable = state.editing_enabled();
    let Json(body) = compute(move || account_lines(&state, editable, &today)).await?;
    Ok(no_store(body))
}

/// `PUT /api/accounts` — several files' account lines, written all or nothing.
pub(crate) async fn save_many(
    State(state): State<AppState>,
    payload: Result<Json<WireSaveMany>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if request.files.is_empty() || request.files.len() > MAX_FILES {
        return Err(AppError::BadRequest(format!(
            "a save names 1 to {MAX_FILES} files; this one named {}",
            request.files.len()
        )));
    }
    for (at, file) in request.files.iter().enumerate() {
        validate_journal_id(&file.journal_id)?;
        if file.edits.len() > MAX_EDITS {
            return Err(AppError::BadRequest(format!(
                "a save may name at most {MAX_EDITS} changes per file; {} named {}",
                quoted(&file.journal_id),
                file.edits.len()
            )));
        }
        if request.files[..at]
            .iter()
            .any(|other| other.journal_id == file.journal_id)
        {
            return Err(AppError::BadRequest(format!(
                "{} is named twice; put all of a file's changes in one entry",
                quoted(&file.journal_id)
            )));
        }
    }
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || save_accounts_many(&state, &request)).await?;
    Ok(no_store(body))
}

/// `POST /api/accounts/rename` — preview, or apply, renaming an account (and
/// its subaccounts) in every posting and declaration.
pub(crate) async fn rename(
    State(state): State<AppState>,
    payload: Result<Json<WireRename>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || {
        let outcome = rename_locked(&state, &request);
        redacted(&state, outcome)
    })
    .await?;
    Ok(no_store(body))
}

/// `PUT /api/accounts/{*journalId}` — rewrite one file's account lines.
pub(crate) async fn save(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<WireSaveAccounts>, JsonRejection>,
) -> Result<Response, AppError> {
    // Shape first, before any filesystem call, so the route is decided on
    // syntax and is never an existence oracle.
    validate_journal_id(&id)?;
    let request = json_body(payload)?;
    if request.edits.len() > MAX_EDITS {
        return Err(AppError::BadRequest(format!(
            "a save may name at most {MAX_EDITS} changes; this one named {}",
            request.edits.len()
        )));
    }
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    // The journal write mutex, shared with imports, aliases and budget: any of
    // them can name the same file. Held across the `.await`, which is why it
    // is a tokio mutex.
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || save_accounts(&state, &id, &request)).await?;
    Ok(no_store(body))
}

/// `POST /api/accounts/file` — create `accounts.journal` and `include` it.
pub(crate) async fn create_file(State(state): State<AppState>) -> Result<Response, AppError> {
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;
    let Json(body) = compute(move || create_accounts_file(&state)).await?;
    Ok(no_store(body))
}

// ===========================================================================
// Reading
// ===========================================================================

/// The whole of `GET`.
fn account_lines(state: &AppState, editable: bool, today: &str) -> Result<WireAccounts, AppError> {
    let snapshot = state.snapshot();
    let can_create_file = editable
        && snapshot
            .storage()
            .is_some_and(|location| can_create(&location, &snapshot.journal).is_ok());
    Ok(WireAccounts {
        editable,
        can_create_file,
        create_file_name: ACCOUNTS_FILE,
        files: account_files(state)?,
        accounts: overview(&snapshot.journal, today)
            .into_iter()
            .map(WireAccountInfo::from)
            .collect(),
    })
}

/// Every journal file worth listing, with its accounts.
///
/// "Worth listing" mirrors `budget_api::budget_lines`'s `listed`, not
/// `alias_api::alias_files`'s narrower "declaring, or root" rule — because
/// (like budget, and unlike aliases) this module has a create-file flow, and
/// a freshly created `accounts.journal` declares nothing yet. If it were
/// excluded until its first declaration there would be nowhere to add one:
///
/// - When some file already declares an account, list exactly those files —
///   "detect where they live", with no filename ever inspected.
/// - When none do, list every writable file the parse read that holds no
///   transactions (a pure directive file — a freshly created
///   `accounts.journal` is exactly this shape). This is what makes the file
///   `POST /api/accounts/file` just created immediately usable.
/// - When there is not even one of those, fall back to the root journal, so a
///   first declaration always has somewhere to go before any button is
///   pressed.
fn account_files(state: &AppState) -> Result<Vec<WireAccountFile>, AppError> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;
    // A journal with no backing file has no files to list.
    let Some(location) = snapshot.storage() else {
        return Ok(Vec::new());
    };
    let targets = location.targets(journal);

    let listed: Vec<&PathBuf> = if journal.accounts.is_empty() {
        let empty: Vec<&PathBuf> = journal
            .source_files
            .iter()
            .filter(|path| holds_no_transactions(&location, &targets, journal, path))
            .collect();
        if empty.is_empty() {
            journal.source_files.first().into_iter().collect()
        } else {
            empty
        }
    } else {
        journal
            .source_files
            .iter()
            .filter(|path| {
                journal
                    .accounts
                    .iter()
                    .any(|decl| &&decl.source_file == path)
            })
            .collect()
    };

    Ok(listed
        .into_iter()
        .filter_map(|key| {
            let path = location.path_of(key)?;
            let target = targets.iter().find(|target| {
                journal_path(&location, journal, &target.id).as_ref() == Some(&path)
            })?;
            let text = location.vault().read_to_string(&path).ok()?;
            let doc = AccountDoc::parse(&text);
            Some(WireAccountFile {
                accounts: doc
                    .lines()
                    .iter()
                    .map(|line| wire_account(&target.id, line))
                    .collect(),
                journal_id: target.id.clone(),
                label: target.label.clone(),
                revision: Fingerprint::of_bytes(text.as_bytes()).token(),
                writable: target.writable,
            })
        })
        .collect())
}

/// Whether `path` is a writable file the parse read that holds no
/// transactions. `journals::targets` already tallies both facts from
/// content, so this is a lookup rather than a second scan. Identical to
/// `budget_api::holds_no_transactions`.
fn holds_no_transactions(
    location: &JournalLocation,
    targets: &[journals::JournalTarget],
    journal: &Journal,
    key: &std::path::Path,
) -> bool {
    let path = location.path_of(key);
    targets.iter().any(|target| {
        target.txn_count == 0
            && target.writable
            && path.is_some()
            && journal_path(location, journal, &target.id) == path
    })
}

/// One account line as the wire carries it.
fn wire_account(journal_id: &str, line: &AccountLine) -> WireAccount {
    WireAccount {
        journal_id: journal_id.to_string(),
        index: line.index,
        line: line.line,
        name: line.name.clone(),
        tags: line
            .tags
            .iter()
            .map(|(name, value)| WireTag {
                name: name.clone(),
                value: value.clone(),
            })
            .collect(),
        note: line.note.clone(),
    }
}

// ===========================================================================
// Writing
// ===========================================================================

/// One file's save, planned and proved against the file, not yet written.
struct PlannedFile {
    target: journals::JournalTarget,
    path: VaultPath,
    /// The bytes read, and the revision a write must still find.
    text: String,
    revision: Revision,
    /// What the edits make of them.
    new_text: String,
}

impl PlannedFile {
    fn changed(&self) -> bool {
        self.new_text != self.text
    }

    /// The listing a save answers with for this file, at the revision of the
    /// bytes it now holds.
    fn response(&self) -> WireAccountFile {
        file_response(
            &self.target,
            &AccountDoc::parse(&self.new_text),
            Fingerprint::of_bytes(self.new_text.as_bytes()).token(),
        )
    }
}

/// Resolve `id`, check it is writable and still at `revision`, and apply and
/// verify `edits` to its text. Every `?` is a decision not to write.
fn plan_file(
    location: &JournalLocation,
    journal: &Journal,
    id: &str,
    revision: &str,
    edits: &[WireAccountEdit],
) -> Result<PlannedFile, AppError> {
    let target = location
        .targets(journal)
        .into_iter()
        .find(|target| target.id == id)
        .ok_or_else(|| unresolved(id))?;
    if !target.writable {
        return Err(AppError::BadRequest(format!(
            "{} cannot be edited: an account can only be written to a regular file inside the \
             journal's own directory, not a symlink or a directory",
            quoted(id)
        )));
    }
    let path = journal_path(location, journal, id).ok_or_else(|| unresolved(id))?;

    let (text, read_revision) = read_journal(location, &path, id)?;
    // Checked BEFORE any index is resolved, so a client editing an older parse
    // is told the file moved rather than "there is no account number 3".
    if Fingerprint::of_bytes(text.as_bytes()).token() != revision {
        return Err(stale(id));
    }

    let doc = AccountDoc::parse(&text);
    let plan = AccountPlan {
        edits: edits.iter().map(edit_from_wire).collect(),
    };
    let new_text = doc.apply(&plan)?;
    doc.verify(&plan, &new_text)?;
    Ok(PlannedFile {
        target,
        path,
        text,
        revision: read_revision,
        new_text,
    })
}

/// The whole of `PUT`, synchronously. Every `?` is a decision not to write.
fn save_accounts(
    state: &AppState,
    id: &str,
    request: &WireSaveAccounts,
) -> Result<WireAccountFile, AppError> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;
    let location = snapshot.storage().ok_or_else(|| unresolved(id))?;
    let planned = plan_file(&location, journal, id, &request.revision, &request.edits)?;

    if !planned.changed() {
        // A no-op writes NOTHING. Writing byte-identical content still bumps
        // mtime, and a user's own watch loop would see a spurious change.
        return Ok(planned.response());
    }

    // The engine proved the account lines are what was asked for and that
    // nothing else moved. This proves the result is still a journal — only
    // this crate knows which journal a file belongs to.
    let overrides = HashMap::from([(planned.path.clone(), planned.new_text.clone())]);
    if location.reparse(&overrides).is_err() {
        // Deliberately no detail: `ParseError::Located` names the file it
        // was reading, and that name is not the caller's to have.
        return Err(AppError::BadRequest(format!(
            "this change would make {} unreadable as part of your journal, so nothing was \
             written",
            quoted(id)
        )));
    }

    // Pinned to the identity and the bytes read above: `Vault::replace` (on
    // the desktop, `pinned::replace`) re-checks both through the descriptor it
    // replaces, right up to the rename, and never follows a link — a symlink
    // swapped in since the read is a `409`, not a write to wherever it points.
    location
        .vault()
        .replace(
            &planned.path,
            planned.new_text.as_bytes(),
            &planned.revision,
        )
        .map_err(|error| match error {
            VaultError::Changed { .. } => stale(id),
            // Only the `ErrorKind`: a write error can carry the temp path.
            error => AppError::Internal(format!(
                "{} could not be written: {}. Nothing else was changed.",
                quoted(id),
                error.kind()
            )),
        })?;

    // The journal changed underneath the editor, so re-open it — otherwise
    // the next edit sees a stale fingerprint and reports a conflict the user
    // did not cause. Logged rather than returned: the write landed, and the
    // file watcher will retry.
    if let Some(Err(error)) = state.reopen_editor() {
        eprintln!("ledgeline: the journal could not be re-read after an account edit: {error}");
    }

    // The new revision comes from what we WROTE, never from a re-read — a
    // re-read could pick up somebody else's write and hand this client a
    // token for bytes it has never seen.
    Ok(planned.response())
}

/// The whole of a bulk `PUT`: every file planned and proved, ONE reparse with
/// all of them standing in, then every file checked against its revision
/// before any is written ([`ledgeline_core::edit::write_files_pinned`]). A
/// stale or refused file writes nothing anywhere.
fn save_accounts_many(state: &AppState, request: &WireSaveMany) -> Result<WireSavedMany, AppError> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;
    let location = snapshot
        .storage()
        .ok_or_else(|| AppError::BadRequest("no journal is open".to_string()))?;
    let planned = request
        .files
        .iter()
        .map(|file| {
            plan_file(
                &location,
                journal,
                &file.journal_id,
                &file.revision,
                &file.edits,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;

    let changed: Vec<&PlannedFile> = planned.iter().filter(|file| file.changed()).collect();
    if !changed.is_empty() {
        let overrides: HashMap<VaultPath, String> = changed
            .iter()
            .map(|file| (file.path.clone(), file.new_text.clone()))
            .collect();
        if location.reparse(&overrides).is_err() {
            return Err(AppError::BadRequest(
                "these changes would make your journal unreadable, so nothing was written"
                    .to_string(),
            ));
        }
        let writes: Vec<(VaultPath, String, Revision)> = changed
            .iter()
            .map(|file| {
                (
                    file.path.clone(),
                    file.new_text.clone(),
                    file.revision.clone(),
                )
            })
            .collect();
        ledgeline_core::edit::write_files_pinned(&**location.vault(), &writes).map_err(
            |error| match error {
                ledgeline_core::EditError::ExternalChange => AppError::Conflict(
                    "a file changed on disk since you opened it, so nothing was written. Reload \
                     it and re-apply your edit."
                        .to_string(),
                ),
                // Only the kind: an I/O error can carry a path.
                ledgeline_core::EditError::Io(io) => {
                    AppError::Internal(format!("the accounts could not be written: {}", io.kind()))
                }
                _ => AppError::Internal("the accounts could not be written".to_string()),
            },
        )?;
        if let Some(Err(error)) = state.reopen_editor() {
            eprintln!("ledgeline: the journal could not be re-read after an account edit: {error}");
        }
    }
    Ok(WireSavedMany {
        files: planned.iter().map(PlannedFile::response).collect(),
    })
}

// ===========================================================================
// Renaming
// ===========================================================================

/// Preview or apply a rename on a clone of the bound editor; an applied one
/// replaces the editor and saves every file it changed in one pass.
fn rename_locked(state: &AppState, request: &WireRename) -> Result<WireRenamed, AppError> {
    let mut guard = lock_editor(state)?;
    let editor = bound(&mut guard)?;
    let before = base_token(editor);
    if request.apply && request.base.as_deref() != Some(before.as_str()) {
        return Err(AppError::Conflict(
            "your journal changed since this rename was previewed, so nothing was written. \
             Look at the preview again."
                .to_string(),
        ));
    }
    let mut staged = editor.clone();
    let summary =
        rename_account(&mut staged, &request.from, &request.to).map_err(|error| match error {
            RenameError::Invalid(message) => AppError::BadRequest(message),
            RenameError::Edit(error) => AppError::from(error),
        })?;
    if summary.transactions == 0 && summary.declarations == 0 && summary.added == 0 {
        return Err(AppError::BadRequest(format!(
            "nothing to rename: only budget or rule lines name {}, and a rename leaves those as \
             written",
            request.from
        )));
    }
    let files = renamed_files(state, &staged, &summary);
    if !request.apply {
        return Ok(renamed_body(request, &summary, files, before));
    }
    *editor = staged;
    save_and_publish(state, &mut guard)?;
    let after = base_token(bound(&mut guard)?);
    Ok(renamed_body(request, &summary, files, after))
}

/// Each changed file by its `journalId`, with whether it is outside the
/// books' folder.
fn renamed_files(
    state: &AppState,
    editor: &ledgeline_core::JournalEditor,
    summary: &RenameSummary,
) -> Vec<(WireRenamedFile, bool)> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;
    let location = snapshot.storage();
    let targets = location
        .as_ref()
        .map(|location| location.targets(journal))
        .unwrap_or_default();
    summary
        .files
        .iter()
        .map(|(path, changes)| {
            let key = editor.vault().key(path);
            let found = location.as_ref().and_then(|location| {
                let at = location.path_of(&key)?;
                targets
                    .iter()
                    .find(|target| location.source_path(journal, &target.id).as_ref() == Some(&at))
            });
            // A file the targets don't name is shown by its bare name, as
            // `journals::targets` names a key outside the include root.
            let bare = path
                .as_str()
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string();
            let (journal_id, label) = found.map_or_else(
                || (bare.clone(), bare.clone()),
                |target| (target.id.clone(), target.label.clone()),
            );
            (
                WireRenamedFile {
                    journal_id,
                    label,
                    changes: *changes,
                },
                summary.outside.contains(path),
            )
        })
        .collect()
}

fn renamed_body(
    request: &WireRename,
    summary: &RenameSummary,
    files: Vec<(WireRenamedFile, bool)>,
    base: String,
) -> WireRenamed {
    let outside_files = files
        .iter()
        .filter(|(_, outside)| *outside)
        .map(|(file, _)| file.journal_id.clone())
        .collect();
    WireRenamed {
        from: request.from.clone(),
        to: request.to.clone(),
        transactions: summary.transactions,
        postings: summary.postings,
        declarations: summary.declarations,
        added: summary.added,
        files: files.into_iter().map(|(file, _)| file).collect(),
        left_behind: summary.left_behind,
        merge: summary.merge,
        outside_files,
        base,
    }
}

/// The file listing a save answers with. Note what it re-reads: nothing. The
/// document is the text we just wrote and the revision is its fingerprint, so
/// the client's next save is against bytes this response describes exactly.
fn file_response(
    target: &journals::JournalTarget,
    doc: &AccountDoc,
    revision: String,
) -> WireAccountFile {
    WireAccountFile {
        accounts: doc
            .lines()
            .iter()
            .map(|line| wire_account(&target.id, line))
            .collect(),
        journal_id: target.id.clone(),
        label: target.label.clone(),
        revision,
        writable: target.writable,
    }
}

/// One wire edit as the engine's.
fn edit_from_wire(edit: &WireAccountEdit) -> AccountEdit {
    let tags_of = |tags: &[WireTag]| {
        tags.iter()
            .map(|tag| (tag.name.clone(), tag.value.clone()))
            .collect()
    };
    match edit {
        WireAccountEdit::Replace { index, tags, note } => AccountEdit::Replace {
            index: *index,
            tags: tags_of(tags),
            note: note.clone(),
        },
        WireAccountEdit::Declare { name, tags, note } => AccountEdit::Declare {
            name: name.clone(),
            tags: tags_of(tags),
            note: note.clone(),
        },
        WireAccountEdit::Delete { index } => AccountEdit::Delete { index: *index },
    }
}

// ===========================================================================
// Creating an accounts file
// ===========================================================================

/// Whether `accounts.journal` may be created, and why not when it may not.
///
/// Two refusals, both about not surprising anyone, mirroring
/// `budget_api::can_create`'s:
///
/// - **The journal already declares an account.** Then it already has a home
///   for declarations, and adding a second one would split them across files
///   for no reason the user asked for.
/// - **Something already sits at `accounts.journal`.** Never overwritten,
///   never appended to, not even when it is empty.
fn can_create(
    location: &JournalLocation,
    journal: &Journal,
) -> Result<(VaultPath, VaultPath), AppError> {
    let main = journal
        .source_files
        .first()
        .and_then(|key| location.path_of(key))
        .ok_or_else(|| AppError::BadRequest("no journal is open".to_string()))?;
    let root = main.parent().ok_or_else(|| {
        AppError::Internal("the open journal has no containing directory".to_string())
    })?;
    if !journal.accounts.is_empty() {
        return Err(AppError::Conflict(
            "this journal already declares accounts, so a new accounts file was not created; add \
             your declaration to the file that holds them"
                .to_string(),
        ));
    }
    let accounts = root
        .child(ACCOUNTS_FILE)
        .map_err(|_| AppError::Internal(format!("{ACCOUNTS_FILE} is not a valid file name")))?;
    // `stat` never follows a link: a dangling symlink at the name is taken.
    if !matches!(location.vault().stat(&accounts), Ok(None)) {
        return Err(already_exists());
    }
    Ok((main, accounts))
}

/// The `409` for a name that is already taken — by the early check above, or by
/// the kernel's `O_EXCL` at the create itself.
fn already_exists() -> AppError {
    AppError::Conflict(format!(
        "a file called {ACCOUNTS_FILE} already sits beside your journal, and Ledgeline will not \
         write over it. Include it from your main journal yourself, or move it aside."
    ))
}

/// Create `accounts.journal` and `include` it from the main journal.
///
/// Same order, and the same safety argument, as `budget_api::create_budget_file`:
/// the new file is written FIRST, the `include` line SECOND (at EOF), and
/// both are proved by a whole-journal re-parse before either lands.
fn create_accounts_file(state: &AppState) -> Result<WireCreatedFile, AppError> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;
    let location = snapshot
        .storage()
        .ok_or_else(|| AppError::BadRequest("no journal is open".to_string()))?;
    let (main, accounts) = can_create(&location, journal)?;

    // Pinned, so the `include` below lands only on the main journal as read
    // here — never through a link swapped in since, never over an edit made in
    // between.
    let (main_text, main_revision) = read_pinned_text(&location, &main).map_err(|error| {
        AppError::unless_not_downloaded(
            &error,
            AppError::Internal(format!("your journal could not be read: {}", error.kind())),
        )
    })?;
    let newline = if main_text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let include_line = format!("include {ACCOUNTS_FILE}");
    let lead = if main_text.is_empty() || main_text.ends_with('\n') {
        String::new()
    } else {
        newline.to_string()
    };
    let new_main = format!("{main_text}{lead}{include_line}{newline}");

    // Prove BOTH files before writing EITHER.
    let overrides = HashMap::from([
        (main.clone(), new_main.clone()),
        (accounts.clone(), ACCOUNTS_FILE_HEADER.to_string()),
    ]);
    if location.reparse(&overrides).is_err() {
        return Err(AppError::BadRequest(
            "including an accounts file would make your journal unreadable, so nothing was \
             written"
                .to_string(),
        ));
    }

    // `Vault::create_new` (on the desktop `O_CREAT | O_EXCL | O_NOFOLLOW`): the
    // "never overwritten" promise `can_create` checked is decided at the create
    // itself, so a file or a symlink planted since that check is refused rather
    // than written through.
    location
        .vault()
        .create_new(&accounts, ACCOUNTS_FILE_HEADER.as_bytes())
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return already_exists();
            }
            AppError::Internal(format!(
                "{ACCOUNTS_FILE} could not be created: {}. Nothing else was changed.",
                error.kind()
            ))
        })?;
    location
        .vault()
        .replace(&main, new_main.as_bytes(), &main_revision)
        .map_err(|error| {
            let reason = match error {
                VaultError::Changed { .. } => {
                    "it changed on disk while this was being done".to_string()
                }
                error => error.kind().to_string(),
            };
            AppError::Internal(format!(
                "{ACCOUNTS_FILE} was created, but your main journal could not be updated to \
                 include it: {}. Add `{include_line}` to it yourself, or delete {ACCOUNTS_FILE}.",
                reason
            ))
        })?;

    if let Some(Err(error)) = state.reopen_editor() {
        eprintln!(
            "ledgeline: the journal could not be re-read after creating an accounts file: {error}"
        );
    }

    let after = state.snapshot();
    let targets = after
        .storage()
        .map(|location| location.targets(&after.journal))
        .unwrap_or_default();
    let main_journal_id = targets
        .iter()
        .find(|target| target.is_root)
        .map_or_else(String::new, |target| target.id.clone());
    Ok(WireCreatedFile {
        journal_id: ACCOUNTS_FILE.to_string(),
        label: ACCOUNTS_FILE.to_string(),
        included_as: include_line,
        main_journal_id,
    })
}

// ===========================================================================
// Handles, parsing and errors
// ===========================================================================

/// The path a `journalId` names, taken from the files the parse actually
/// read. Security layer 2, identical to `alias_api::journal_path`.
fn journal_path(location: &JournalLocation, journal: &Journal, id: &str) -> Option<VaultPath> {
    location.source_path(journal, id)
}

/// Layer 1: shape, before any filesystem call. Identical to
/// `alias_api::validate_journal_id`.
fn validate_journal_id(id: &str) -> Result<(), AppError> {
    let refuse = |why: &str| {
        Err(AppError::BadRequest(format!(
            "{} is not a journal id: {why}",
            quoted(id)
        )))
    };
    if id.is_empty() {
        return refuse("it is empty");
    }
    if id.len() > MAX_ID_BYTES {
        return refuse("it is longer than any path this system can hold");
    }
    if id.starts_with('/') || id.contains('\\') || id.contains(':') {
        return refuse("it must be a relative path with forward slashes");
    }
    if id.chars().any(char::is_control) {
        return refuse("it contains a control character");
    }
    let components: Vec<&str> = id.split('/').collect();
    if components.len() > MAX_ID_COMPONENTS {
        return refuse("it has more path components than the journal scan produces");
    }
    if components
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return refuse("every component must be a plain file or directory name");
    }
    Ok(())
}

/// Read one journal file, reporting only what the caller already knows, with
/// the [`Revision`] a later write of it must still match — identity and
/// fingerprint from one read.
///
/// Never follows a symlink: the path is the real one the snapshot resolved, so
/// a link there now was swapped in since, and that is a stale revision.
fn read_journal(
    location: &JournalLocation,
    path: &VaultPath,
    id: &str,
) -> Result<(String, Revision), AppError> {
    read_pinned_text(location, path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            return stale(id);
        }
        AppError::Internal(format!(
            "{} could not be read: {}",
            quoted(id),
            error.kind()
        ))
    })
}

/// A journal file's text and the [`Revision`] a later write of it must still
/// match — identity and fingerprint from one read, never through a link at the
/// final component. As an `io::Error` so callers branch on its kind: a symlink
/// or non-regular file is `InvalidInput`, non-UTF-8 is `InvalidData`.
fn read_pinned_text(
    location: &JournalLocation,
    path: &VaultPath,
) -> std::io::Result<(String, Revision)> {
    let (bytes, revision) = location
        .vault()
        .read_pinned(path, None)
        .map_err(std::io::Error::from)?;
    let text = String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    Ok((text, revision))
}

/// A `404` that quotes only the caller's own handle.
fn unresolved(id: &str) -> AppError {
    AppError::NotFound(format!("no journal file called {}", quoted(id)))
}

/// The one `409`. One message for every staleness check, deliberately.
fn stale(id: &str) -> AppError {
    AppError::Conflict(format!(
        "{} changed on disk since you opened it, so nothing was written. Reload it and re-apply \
         your edit.",
        quoted(id)
    ))
}

/// A caller-supplied handle, escaped and clipped for an error body.
fn quoted(value: &str) -> String {
    /// Long enough to recognise your own id, short enough that a hostile one
    /// cannot make a large response.
    const MAX_CHARS: usize = 120;
    let clipped: String = value.chars().take(MAX_CHARS).collect();
    let ellipsis = if clipped.chars().count() < value.chars().count() {
        "…"
    } else {
        ""
    };
    format!("{clipped:?}{ellipsis}")
}

impl From<AccountError> for AppError {
    /// Every account error is the caller's: a stale index, a duplicate, or a
    /// value this module will not write. The one exception is
    /// [`AccountError::RoundTripMismatch`], which is **ours** — given `apply`'s
    /// own output the only way to reach it is a bug in the engine — so it is a
    /// `500`.
    fn from(error: AccountError) -> Self {
        match error {
            AccountError::RoundTripMismatch => Self::Internal(error.to_string()),
            other => Self::BadRequest(other.to_string()),
        }
    }
}
