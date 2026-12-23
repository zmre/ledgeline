//! The **account list editor**'s routes without the transport: the wire
//! shapes of `GET /api/accounts`, `PUT /api/accounts/{*journalId}`, `PUT
//! /api/accounts` (several files, all or nothing), `POST
//! /api/accounts/rename` and `POST /api/accounts/file`, and the work behind
//! each. Ledgeline's server and Ledgeline Reporter's both answer these
//! routes (one shared editor, `packages/ui/src/accounts`), each
//! with its own state, locks and error type around the same functions.
//!
//! An `account` declaration is the chart-of-accounts entry this module
//! presents and edits: its tags and a free-text note. See [`super`] for why
//! the document model needs no lock the way [`crate::aliases`] does.
//!
//! # The write path
//!
//! Five layers: the handle resolves by exact membership in
//! [`journals::targets_in`], never by path arithmetic ([`source_path`]); the
//! revision is a [`Fingerprint`] over the file's raw bytes, checked on read
//! and again immediately before the write; the rewrite is
//! [`AccountDoc::apply`], a span splice; [`AccountDoc::verify`] must agree,
//! and then the whole journal is re-parsed with the edited text in memory
//! through the journal's vault; one [`Vault::replace`] (on the desktop
//! `pinned::replace`), pinned to the identity and bytes read, is the last
//! statement that can have an effect.
//!
//! # Creating `accounts.journal`
//!
//! [`create_file`] writes the new file FIRST and the `include` line SECOND
//! (an `include` naming a file that is not there is a journal that does not
//! parse, so a failed second write leaves only an unreferenced file, never a
//! broken journal), and both are proved by a whole-journal re-parse before
//! either lands.
//!
//! # No absolute path is ever echoed
//!
//! Errors quote the caller's own `journalId`; a whole-journal parse failure
//! is reported without the parser's diagnostic text, because
//! `ParseError::Located` names the file it was reading and that name is not
//! the caller's to have.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::overview::{AccountOverview, overview};
use super::rename::{RenameError, RenameSummary, base_token, rename_account};
use super::{AccountDoc, AccountEdit, AccountError, AccountLine, AccountPlan};
use crate::edit::{EditError, Fingerprint, JournalEditor};
use crate::journals::{self, JournalTarget};
use crate::model::{AccountDeclaration, Journal};
use crate::new_ledger::{ACCOUNTS_FILE, ACCOUNTS_FILE_HEADER};
use crate::parse::parse_journal_in;
use crate::vault::{Revision, Vault, VaultError, VaultPath};

/// How many changes one `PUT` may name. A bound on the request, not on the
/// user: the same number the alias and rules routes use.
pub const MAX_EDITS: usize = 200;

/// How many files one bulk `PUT /api/accounts` may name.
pub const MAX_FILES: usize = 50;

/// Longest accepted `journalId`, in bytes, and how many components it may
/// have. The same numbers every other journal-file route uses.
const MAX_ID_BYTES: usize = 1024;
/// See [`MAX_ID_BYTES`].
const MAX_ID_COMPONENTS: usize = 9;

/// Why a request was refused. Each host maps these onto its own error type
/// (the status follows the variant). Nothing was written when one is
/// returned, except where [`ServiceError::Internal`]'s message says so.
#[derive(Debug)]
pub enum ServiceError {
    /// `400`: the caller's request.
    BadRequest(String),
    /// `404`: a `journalId` the journal doesn't read.
    NotFound(String),
    /// `409`: a file changed since it was read, or a name is taken.
    Conflict(String),
    /// `500`.
    Internal(String),
    /// A file couldn't be read: the I/O error (a host may treat a not-yet-
    /// downloaded cloud file specially) and the sentence to show otherwise.
    Unreadable {
        /// What the read answered.
        error: std::io::Error,
        /// What to say.
        message: String,
    },
    /// The journal editor refused a rename's edit.
    Edit(EditError),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(m) | Self::NotFound(m) | Self::Conflict(m) | Self::Internal(m) => {
                f.write_str(m)
            }
            Self::Unreadable { message, .. } => f.write_str(message),
            Self::Edit(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ServiceError {}

impl From<AccountError> for ServiceError {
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

/// Where the open journal lives: its vault and main file. The handles,
/// reads, proofs and writes below all go through it.
#[derive(Clone, Copy)]
pub struct Books<'a> {
    /// The vault every journal-tree read and write goes through.
    pub vault: &'a dyn Vault,
    /// The main journal file's place in it.
    pub main: &'a VaultPath,
}

impl Books<'_> {
    /// The vault path for a key the parse recorded.
    fn path_of(&self, key: &Path) -> Option<VaultPath> {
        self.vault.vault_path(key).ok()
    }

    fn targets(&self, journal: &Journal) -> Vec<JournalTarget> {
        journals::targets_in(self.vault, journal)
    }

    /// Re-parse the whole journal with `overrides` standing in for those files.
    fn still_parses(&self, overrides: &HashMap<VaultPath, String>) -> bool {
        parse_journal_in(self.vault, self.main, overrides).is_ok()
    }

    /// [`source_path`] in these books.
    fn source_path(&self, journal: &Journal, id: &str) -> Option<VaultPath> {
        source_path(self.vault, self.main, journal, id)
    }
}

/// The vault path a `journalId` names, taken from the files the parse
/// actually read: the id joined to the include root (the main file's
/// folder), and then only if that is one of `journal`'s source files.
/// Security layer 2 of every journal-file route — an id that is not a file
/// the journal already reads resolves to nothing.
#[must_use]
pub fn source_path(
    vault: &dyn Vault,
    main: &VaultPath,
    journal: &Journal,
    id: &str,
) -> Option<VaultPath> {
    // Only an id that is ALREADY in normal form can match, as only an exact
    // `root.join(id)` could before: `a/../b` is not a spelling of `b` here.
    let relative = VaultPath::new(id).ok().filter(|path| path.as_str() == id)?;
    let candidate = main.parent().unwrap_or_default().join_path(&relative);
    journal
        .source_files
        .iter()
        .any(|key| vault.vault_path(key).ok().as_ref() == Some(&candidate))
        .then_some(candidate)
}

// ===========================================================================
// Wire types
// ===========================================================================

/// `GET /api/accounts` — every account the open journal declares.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAccounts {
    /// `false` means the screen is read-only and says why.
    pub editable: bool,
    /// Whether `POST /api/accounts/file` would succeed. Drives the "create
    /// one" button, so the UI never offers a button that would `409`.
    pub can_create_file: bool,
    /// The name that button would create, so the UI can say it out loud.
    pub create_file_name: &'static str,
    /// The journal files that declare an account, plus the root journal —
    /// which is always offered, even with none, because it is where a first
    /// declaration goes.
    pub files: Vec<WireAccountFile>,
    /// Every account the journal knows — posted to, declared, or an implied
    /// parent — with what the editor shows before it is opened.
    pub accounts: Vec<WireAccountInfo>,
}

/// One account's overview ([`super::overview`]).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAccountInfo {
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
    /// The type the name points to in another language, or `null`.
    name_hint: Option<WireNameHint>,
}

/// [`crate::reports::NameHint`]: `ingresos` is Spanish for revenue.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireNameHint {
    /// The account the word names: the root, or a bank or cash subaccount.
    account: String,
    /// `A L E R X C`.
    #[serde(rename = "type")]
    account_type: &'static str,
    /// That account's last segment, as written.
    word: String,
    /// English names of the languages that use the word.
    languages: Vec<&'static str>,
}

/// The summary figure: `Balance`, `This year` or `This month`.
#[derive(Debug, Serialize)]
pub struct WireFigure {
    label: &'static str,
    value: String,
}

/// A tag name and how many recent postings carry it.
#[derive(Debug, Serialize)]
pub struct WireTagCount {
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
            name_hint: account.name_hint.map(|hint| WireNameHint {
                account: hint.account,
                account_type: super::overview::single_letter(hint.account_type),
                word: hint.word,
                languages: hint.languages,
            }),
        }
    }
}

/// One journal file's `account` declarations.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAccountFile {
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
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAccount {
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
    /// A later declaration of an account declared earlier (in this file or
    /// another). hledger merges the two; the editor shows and writes the
    /// first, and lists these beside it. Always `false` in a save's answer,
    /// which describes one file only; the listing that follows has it.
    repeat: bool,
}

/// One tag.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireTag {
    /// The tag name, e.g. `type`.
    pub name: String,
    /// The tag value, e.g. `A`. May be empty (a marker tag).
    pub value: String,
}

/// `PUT /api/accounts/{*journalId}`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireSaveAccounts {
    /// The revision this edit was planned against.
    pub revision: String,
    /// The changes. Unlike a rules-file save, omission is not itself a
    /// delete — removing a declaration takes an explicit `delete` edit
    /// naming the line, so a client that sends one edit changes one line.
    pub edits: Vec<WireAccountEdit>,
}

/// One change. `kind` is the tag, so an unknown one is a `400` rather than a
/// silently different edit.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum WireAccountEdit {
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
    /// [`AccountEdit::Delete`].
    Delete {
        /// Which line, by [`WireAccount::index`].
        index: usize,
    },
}

/// `PUT /api/accounts` — several files' edits, saved all or nothing.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireSaveMany {
    /// Each file's edits.
    pub files: Vec<WireFileEdits>,
}

/// One file's part of a bulk save.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireFileEdits {
    /// The file.
    pub journal_id: String,
    /// The revision its edits were planned against.
    pub revision: String,
    /// Its edits.
    pub edits: Vec<WireAccountEdit>,
}

/// What a bulk save wrote: each named file at its new revision.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireSavedMany {
    files: Vec<WireAccountFile>,
}

/// `POST /api/accounts/rename`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireRename {
    /// The account to rename (its subaccounts follow).
    pub from: String,
    /// Its new name.
    pub to: String,
    /// The preview's `base`; required to apply.
    #[serde(default)]
    pub base: Option<String>,
    /// `false` previews, `true` writes.
    #[serde(default)]
    pub apply: bool,
}

/// A rename's preview, or what an applied one wrote.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRenamed {
    from: String,
    to: String,
    transactions: usize,
    postings: usize,
    declarations: usize,
    added: usize,
    files: Vec<WireRenamedFile>,
    left_behind: usize,
    merge: bool,
    /// Tags a merge carries onto the target's declaration, `account: name: value`.
    carried_tags: Vec<String>,
    /// Comment text of a merged declaration too long to carry, and the
    /// indented comments hledger ignored under it: they go.
    dropped_comments: Vec<String>,
    /// Said, not refused: a merged declaration kept because it has `alias`
    /// (or other subdirective) lines under it. One sentence each.
    warnings: Vec<String>,
    /// Changed files outside the books' folder, by `journalId`: the rename
    /// writes through to them, as any edit of yours does.
    outside_files: Vec<String>,
    /// The books as previewed (or, applied, as written). Echo it to apply.
    base: String,
}

/// One file a rename changes.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRenamedFile {
    journal_id: String,
    label: String,
    /// Transactions and directive lines changed in it.
    changes: usize,
}

/// `POST /api/accounts/file` — what was created.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireCreatedFile {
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
// Request shape
// ===========================================================================

/// Layer 1: a `journalId`'s shape, before any filesystem call, so a route is
/// decided on syntax and is never an existence oracle.
///
/// # Errors
/// [`ServiceError::BadRequest`] saying what is wrong with it.
pub fn validate_journal_id(id: &str) -> Result<(), ServiceError> {
    let refuse = |why: &str| {
        Err(ServiceError::BadRequest(format!(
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

/// A one-file save's bounds.
///
/// # Errors
/// [`ServiceError::BadRequest`] for too many edits.
pub fn check_save(request: &WireSaveAccounts) -> Result<(), ServiceError> {
    if request.edits.len() > MAX_EDITS {
        return Err(ServiceError::BadRequest(format!(
            "a save may name at most {MAX_EDITS} changes; this one named {}",
            request.edits.len()
        )));
    }
    Ok(())
}

/// A bulk save's shape: 1 to [`MAX_FILES`] distinct, well-formed files, each
/// with at most [`MAX_EDITS`] edits.
///
/// # Errors
/// [`ServiceError::BadRequest`] naming the problem.
pub fn check_save_many(request: &WireSaveMany) -> Result<(), ServiceError> {
    if request.files.is_empty() || request.files.len() > MAX_FILES {
        return Err(ServiceError::BadRequest(format!(
            "a save names 1 to {MAX_FILES} files; this one named {}",
            request.files.len()
        )));
    }
    for (at, file) in request.files.iter().enumerate() {
        validate_journal_id(&file.journal_id)?;
        if file.edits.len() > MAX_EDITS {
            return Err(ServiceError::BadRequest(format!(
                "a save may name at most {MAX_EDITS} changes per file; {} named {}",
                quoted(&file.journal_id),
                file.edits.len()
            )));
        }
        if request.files[..at]
            .iter()
            .any(|other| other.journal_id == file.journal_id)
        {
            return Err(ServiceError::BadRequest(format!(
                "{} is named twice; put all of a file's changes in one entry",
                quoted(&file.journal_id)
            )));
        }
    }
    Ok(())
}

// ===========================================================================
// Reading
// ===========================================================================

/// The whole of `GET`: the declaring files and every account's overview as
/// of `today`. `editable: false` lists them read-only.
#[must_use]
pub fn listing(books: Books<'_>, journal: &Journal, editable: bool, today: &str) -> WireAccounts {
    WireAccounts {
        editable,
        can_create_file: editable && can_create(books, journal).is_ok(),
        create_file_name: ACCOUNTS_FILE,
        files: account_files(books, journal),
        accounts: overview(journal, today)
            .into_iter()
            .map(WireAccountInfo::from)
            .collect(),
    }
}

/// Every journal file worth listing, with its accounts.
///
/// - When some file already declares an account, list exactly those files —
///   "detect where they live", with no filename ever inspected.
/// - When none do, list every writable file the parse read that holds no
///   transactions (a pure directive file — a freshly created
///   `accounts.journal` is exactly this shape). This is what makes the file
///   [`create_file`] just created immediately usable.
/// - When there is not even one of those, fall back to the root journal, so a
///   first declaration always has somewhere to go before any button is
///   pressed.
fn account_files(books: Books<'_>, journal: &Journal) -> Vec<WireAccountFile> {
    let targets = books.targets(journal);
    // Where each later declaration of an account declared already sits.
    let repeats: HashSet<(&Path, u32)> = journal
        .accounts
        .iter()
        .flat_map(|decl| &decl.repeats)
        .map(|repeat| (repeat.source_file.as_path(), repeat.position.line))
        .collect();
    let listed: Vec<&PathBuf> = if journal.accounts.is_empty() {
        let empty: Vec<&PathBuf> = journal
            .source_files
            .iter()
            .filter(|path| holds_no_transactions(books, &targets, journal, path))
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
                    .flat_map(AccountDeclaration::directives)
                    .any(|decl| &&decl.source_file == path)
            })
            .collect()
    };

    listed
        .into_iter()
        .filter_map(|key| {
            let path = books.path_of(key)?;
            let target = targets
                .iter()
                .find(|target| books.source_path(journal, &target.id).as_ref() == Some(&path))?;
            let text = books.vault.read_to_string(&path).ok()?;
            Some(file_response(
                target,
                &AccountDoc::parse(&text),
                Fingerprint::of_bytes(text.as_bytes()).token(),
                |line| repeats.contains(&(key.as_path(), line)),
            ))
        })
        .collect()
}

/// Whether `key` is a writable file the parse read that holds no
/// transactions. [`journals::targets_in`] already tallies both facts from
/// content, so this is a lookup rather than a second scan.
fn holds_no_transactions(
    books: Books<'_>,
    targets: &[JournalTarget],
    journal: &Journal,
    key: &Path,
) -> bool {
    let path = books.path_of(key);
    targets.iter().any(|target| {
        target.txn_count == 0
            && target.writable
            && path.is_some()
            && books.source_path(journal, &target.id) == path
    })
}

/// One account line as the wire carries it.
fn wire_account(journal_id: &str, line: &AccountLine, repeat: bool) -> WireAccount {
    WireAccount {
        repeat,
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

/// The file listing a save answers with. Note what it re-reads: nothing. The
/// document is the text just written and the revision is its fingerprint, so
/// the client's next save is against bytes this response describes exactly.
fn file_response(
    target: &JournalTarget,
    doc: &AccountDoc,
    revision: String,
    repeat: impl Fn(u32) -> bool,
) -> WireAccountFile {
    WireAccountFile {
        accounts: doc
            .lines()
            .iter()
            .map(|line| wire_account(&target.id, line, repeat(line.line)))
            .collect(),
        journal_id: target.id.clone(),
        label: target.label.clone(),
        revision,
        writable: target.writable,
    }
}

// ===========================================================================
// Writing
// ===========================================================================

/// One file's save, planned and proved against the file, not yet written.
struct PlannedFile {
    target: JournalTarget,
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
            |_| false,
        )
    }
}

/// Resolve `id`, check it is writable and still at `revision`, and apply and
/// verify `edits` to its text. Every `?` is a decision not to write.
fn plan_file(
    books: Books<'_>,
    journal: &Journal,
    id: &str,
    revision: &str,
    edits: &[WireAccountEdit],
) -> Result<PlannedFile, ServiceError> {
    let target = books
        .targets(journal)
        .into_iter()
        .find(|target| target.id == id)
        .ok_or_else(|| unresolved(id))?;
    if !target.writable {
        return Err(ServiceError::BadRequest(format!(
            "{} cannot be edited: an account can only be written to a regular file inside the \
             journal's own directory, not a symlink or a directory",
            quoted(id)
        )));
    }
    let path = books
        .source_path(journal, id)
        .ok_or_else(|| unresolved(id))?;

    let (text, read_revision) = read_journal(books, &path, id)?;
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

/// What a save answered, and whether it wrote anything (a host re-reads its
/// journal only then).
#[derive(Debug)]
pub struct Saved<T> {
    /// The answer.
    pub body: T,
    /// Whether a file was written.
    pub written: bool,
}

/// The whole of a one-file `PUT`. Every `?` is a decision not to write.
///
/// # Errors
/// A [`ServiceError`]; nothing was written.
pub fn save_file(
    books: Books<'_>,
    journal: &Journal,
    id: &str,
    request: &WireSaveAccounts,
) -> Result<Saved<WireAccountFile>, ServiceError> {
    let planned = plan_file(books, journal, id, &request.revision, &request.edits)?;

    if !planned.changed() {
        // A no-op writes NOTHING. Writing byte-identical content still bumps
        // mtime, and a user's own watch loop would see a spurious change.
        return Ok(Saved {
            body: planned.response(),
            written: false,
        });
    }

    // The engine proved the account lines are what was asked for and that
    // nothing else moved. This proves the result is still a journal.
    let overrides = HashMap::from([(planned.path.clone(), planned.new_text.clone())]);
    if !books.still_parses(&overrides) {
        // Deliberately no detail: `ParseError::Located` names the file it
        // was reading, and that name is not the caller's to have.
        return Err(ServiceError::BadRequest(format!(
            "this change would make {} unreadable as part of your journal, so nothing was \
             written",
            quoted(id)
        )));
    }

    // Pinned to the identity and the bytes read above: `Vault::replace` (on
    // the desktop, `pinned::replace`) re-checks both through the descriptor it
    // replaces, right up to the rename, and never follows a link — a symlink
    // swapped in since the read is a `409`, not a write to wherever it points.
    books
        .vault
        .replace(
            &planned.path,
            planned.new_text.as_bytes(),
            &planned.revision,
        )
        .map_err(|error| match error {
            VaultError::Changed { .. } => stale(id),
            // Only the `ErrorKind`: a write error can carry the temp path.
            error => ServiceError::Internal(format!(
                "{} could not be written: {}. Nothing else was changed.",
                quoted(id),
                error.kind()
            )),
        })?;

    // The new revision comes from what we WROTE, never from a re-read — a
    // re-read could pick up somebody else's write and hand this client a
    // token for bytes it has never seen.
    Ok(Saved {
        body: planned.response(),
        written: true,
    })
}

/// The whole of a bulk `PUT`: every file planned and proved, ONE reparse with
/// all of them standing in, then every file checked against its revision
/// before any is written ([`crate::edit::write_files_pinned`]). A stale or
/// refused file writes nothing anywhere. Call [`check_save_many`] first.
///
/// # Errors
/// A [`ServiceError`]; nothing was written.
pub fn save_files(
    books: Books<'_>,
    journal: &Journal,
    request: &WireSaveMany,
) -> Result<Saved<WireSavedMany>, ServiceError> {
    let planned = request
        .files
        .iter()
        .map(|file| {
            plan_file(
                books,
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
        if !books.still_parses(&overrides) {
            return Err(ServiceError::BadRequest(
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
        crate::edit::write_files_pinned(books.vault, &writes).map_err(|error| match error {
            EditError::ExternalChange => ServiceError::Conflict(
                "a file changed on disk since you opened it, so nothing was written. Reload it \
                 and re-apply your edit."
                    .to_string(),
            ),
            // Only the kind: an I/O error can carry a path.
            EditError::Io(io) => {
                ServiceError::Internal(format!("the accounts could not be written: {}", io.kind()))
            }
            _ => ServiceError::Internal("the accounts could not be written".to_string()),
        })?;
    }
    Ok(Saved {
        body: WireSavedMany {
            files: planned.iter().map(PlannedFile::response).collect(),
        },
        written: !changed.is_empty(),
    })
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
// Renaming
// ===========================================================================

/// A rename staged on a clone of the books' editor: what applying it writes
/// ([`Self::editor`], saved by the host), and the answer to give.
pub struct StagedRename {
    /// The editor with the rename applied, not yet saved.
    pub editor: JournalEditor,
    /// The answer: a preview (its `base` the books as read), or for an
    /// applied rename the host fills the `base` after saving
    /// ([`StagedRename::applied`]).
    pub body: WireRenamed,
}

impl StagedRename {
    /// The answer once the staged editor has been saved, its `base` the
    /// books as now written.
    #[must_use]
    pub fn applied(mut self, saved: &JournalEditor) -> WireRenamed {
        self.body.base = base_token(saved);
        self.body
    }
}

/// Stage `request` on a clone of `editor` (the books as the host holds them;
/// `journal` its parse): refused when applying against a different `base`,
/// or when nothing but `~`/`=` lines name the account.
///
/// # Errors
/// [`ServiceError::Conflict`] for a stale `base`; [`ServiceError::BadRequest`]
/// for a name that can't be used or nothing to rename;
/// [`ServiceError::Edit`] when the editor refuses.
pub fn stage_rename(
    books: Books<'_>,
    journal: &Journal,
    editor: &JournalEditor,
    request: &WireRename,
) -> Result<StagedRename, ServiceError> {
    let before = base_token(editor);
    if request.apply && request.base.as_deref() != Some(before.as_str()) {
        return Err(ServiceError::Conflict(
            "your journal changed since this rename was previewed, so nothing was written. \
             Look at the preview again."
                .to_string(),
        ));
    }
    let mut staged = editor.clone();
    let summary =
        rename_account(&mut staged, &request.from, &request.to).map_err(|error| match error {
            RenameError::Invalid(message) => ServiceError::BadRequest(message),
            RenameError::Edit(error) => ServiceError::Edit(error),
        })?;
    if summary.transactions == 0 && summary.declarations == 0 && summary.added == 0 {
        return Err(ServiceError::BadRequest(format!(
            "nothing to rename: only budget or rule lines name {}, and a rename leaves those as \
             written",
            request.from
        )));
    }
    let files = renamed_files(books, journal, &staged, &summary);
    Ok(StagedRename {
        body: renamed_body(request, &summary, files, before),
        editor: staged,
    })
}

/// Each changed file by its `journalId`, with whether it is outside the
/// books' folder.
fn renamed_files(
    books: Books<'_>,
    journal: &Journal,
    editor: &JournalEditor,
    summary: &RenameSummary,
) -> Vec<(WireRenamedFile, bool)> {
    let targets = books.targets(journal);
    summary
        .files
        .iter()
        .map(|(path, changes)| {
            let key = editor.vault().key(path);
            let found = books.path_of(&key).and_then(|at| {
                targets
                    .iter()
                    .find(|target| books.source_path(journal, &target.id).as_ref() == Some(&at))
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
        carried_tags: summary.carried.clone(),
        dropped_comments: summary.dropped.clone(),
        warnings: summary.warnings.clone(),
        outside_files,
        base,
    }
}

// ===========================================================================
// Creating an accounts file
// ===========================================================================

/// Whether `accounts.journal` may be created, and why not when it may not:
///
/// - **The journal already declares an account.** Then it already has a home
///   for declarations, and adding a second one would split them across files
///   for no reason the user asked for.
/// - **Something already sits at `accounts.journal`.** Never overwritten,
///   never appended to, not even when it is empty.
fn can_create(books: Books<'_>, journal: &Journal) -> Result<VaultPath, ServiceError> {
    let root = books.main.parent().ok_or_else(|| {
        ServiceError::Internal("the open journal has no containing directory".to_string())
    })?;
    if !journal.accounts.is_empty() {
        return Err(ServiceError::Conflict(
            "this journal already declares accounts, so a new accounts file was not created; add \
             your declaration to the file that holds them"
                .to_string(),
        ));
    }
    let accounts = root
        .child(ACCOUNTS_FILE)
        .map_err(|_| ServiceError::Internal(format!("{ACCOUNTS_FILE} is not a valid file name")))?;
    // `stat` never follows a link: a dangling symlink at the name is taken.
    if !matches!(books.vault.stat(&accounts), Ok(None)) {
        return Err(already_exists());
    }
    Ok(accounts)
}

/// The `409` for a name that is already taken — by the early check above, or by
/// the kernel's `O_EXCL` at the create itself.
fn already_exists() -> ServiceError {
    ServiceError::Conflict(format!(
        "a file called {ACCOUNTS_FILE} already sits beside your journal, and Ledgeline will not \
         write over it. Include it from your main journal yourself, or move it aside."
    ))
}

/// Create `accounts.journal` beside the main journal and `include` it: the
/// new file FIRST, the `include` line SECOND (at EOF), both proved by a
/// whole-journal re-parse before either lands.
///
/// # Errors
/// A [`ServiceError`]. A failed second write leaves only the new,
/// unreferenced file, and says so.
pub fn create_file(books: Books<'_>, journal: &Journal) -> Result<WireCreatedFile, ServiceError> {
    let main = books.main.clone();
    let accounts = can_create(books, journal)?;

    // Pinned, so the `include` below lands only on the main journal as read
    // here — never through a link swapped in since, never over an edit made in
    // between.
    let (main_text, main_revision) =
        read_pinned_text(books, &main).map_err(|error| ServiceError::Unreadable {
            message: format!("your journal could not be read: {}", error.kind()),
            error,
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
    let Ok(proved) = parse_journal_in(books.vault, books.main, &overrides) else {
        return Err(ServiceError::BadRequest(
            "including an accounts file would make your journal unreadable, so nothing was \
             written"
                .to_string(),
        ));
    };

    // `Vault::create_new` (on the desktop `O_CREAT | O_EXCL | O_NOFOLLOW`): the
    // "never overwritten" promise `can_create` checked is decided at the create
    // itself, so a file or a symlink planted since that check is refused rather
    // than written through.
    books
        .vault
        .create_new(&accounts, ACCOUNTS_FILE_HEADER.as_bytes())
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return already_exists();
            }
            ServiceError::Internal(format!(
                "{ACCOUNTS_FILE} could not be created: {}. Nothing else was changed.",
                error.kind()
            ))
        })?;
    books
        .vault
        .replace(&main, new_main.as_bytes(), &main_revision)
        .map_err(|error| {
            let reason = match error {
                VaultError::Changed { .. } => {
                    "it changed on disk while this was being done".to_string()
                }
                error => error.kind().to_string(),
            };
            ServiceError::Internal(format!(
                "{ACCOUNTS_FILE} was created, but your main journal could not be updated to \
                 include it: {reason}. Add `{include_line}` to it yourself, or delete \
                 {ACCOUNTS_FILE}."
            ))
        })?;

    let main_journal_id = books
        .targets(&proved.journal)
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
// Reads and errors
// ===========================================================================

/// Read one journal file, reporting only what the caller already knows, with
/// the [`Revision`] a later write of it must still match — identity and
/// fingerprint from one read. Never follows a symlink: a link there now was
/// swapped in since, and that is a stale revision.
fn read_journal(
    books: Books<'_>,
    path: &VaultPath,
    id: &str,
) -> Result<(String, Revision), ServiceError> {
    read_pinned_text(books, path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            return stale(id);
        }
        ServiceError::Internal(format!(
            "{} could not be read: {}",
            quoted(id),
            error.kind()
        ))
    })
}

/// A journal file's text and its [`Revision`]. As an `io::Error` so callers
/// branch on its kind: a symlink or non-regular file is `InvalidInput`,
/// non-UTF-8 is `InvalidData`.
fn read_pinned_text(books: Books<'_>, path: &VaultPath) -> std::io::Result<(String, Revision)> {
    let (bytes, revision) = books
        .vault
        .read_pinned(path, None)
        .map_err(std::io::Error::from)?;
    let text = String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    Ok((text, revision))
}

/// A `404` that quotes only the caller's own handle.
fn unresolved(id: &str) -> ServiceError {
    ServiceError::NotFound(format!("no journal file called {}", quoted(id)))
}

/// The one `409`. One message for every staleness check, deliberately.
fn stale(id: &str) -> ServiceError {
    ServiceError::Conflict(format!(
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::vault::MemVault;

    fn vp(path: &str) -> VaultPath {
        VaultPath::new(path).unwrap()
    }

    fn parse(vault: &dyn Vault, main: &VaultPath) -> Journal {
        parse_journal_in(vault, main, &HashMap::new())
            .unwrap()
            .journal
    }

    #[test]
    fn source_paths_resolve_only_files_the_journal_reads() {
        let vault = MemVault::new()
            .with_file("books/main.journal", "include 2026/a.journal\n")
            .with_file("books/2026/a.journal", "")
            .with_file("books/other.journal", "");
        let main = vp("books/main.journal");
        let journal = parse(&vault, &main);
        assert_eq!(
            source_path(&vault, &main, &journal, "2026/a.journal"),
            Some(vp("books/2026/a.journal"))
        );
        assert_eq!(source_path(&vault, &main, &journal, "other.journal"), None);
        assert_eq!(
            source_path(&vault, &main, &journal, "../books/main.journal"),
            None
        );
    }

    /// Each account names the type its name points to in another language,
    /// as `nameHint`, whatever the journal declares; `null` otherwise.
    #[test]
    fn the_listing_names_the_type_a_name_points_to() {
        let vault = MemVault::new().with_file(
            "main.journal",
            "2026-01-01\n    Activo:Caja  $1\n    Ingresos:Cursos\n",
        );
        let main = vp("main.journal");
        let journal = parse(&vault, &main);
        let books = Books {
            vault: &vault,
            main: &main,
        };
        let listed = serde_json::to_value(listing(books, &journal, true, "2026-06-01")).unwrap();
        let hint = |name: &str| {
            listed["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["name"] == name)
                .unwrap_or_else(|| panic!("{name}"))["nameHint"]
                .clone()
        };
        assert_eq!(
            hint("Ingresos:Cursos"),
            serde_json::json!({"account": "Ingresos", "type": "R", "word": "Ingresos", "languages": ["Spanish"]})
        );
        assert_eq!(hint("Activo:Caja")["type"], "C");
        assert_eq!(
            hint("Activo")["languages"],
            serde_json::json!(["Spanish", "Portuguese"])
        );
    }

    #[test]
    fn a_save_writes_one_tag_and_a_stale_one_writes_nothing() {
        let vault = Arc::new(MemVault::new().with_file(
            "main.journal",
            "account assets:cash  ; type: C\n\n2026-01-01\n    assets:cash  $1\n    equity\n",
        ));
        let main = vp("main.journal");
        let journal = parse(&*vault, &main);
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        let listed = listing(books, &journal, true, "2026-06-01");
        assert_eq!(listed.files.len(), 1);
        let revision = listed.files[0].revision.clone();
        let request = WireSaveAccounts {
            revision: revision.clone(),
            edits: vec![WireAccountEdit::Replace {
                index: 0,
                tags: vec![
                    WireTag {
                        name: "type".into(),
                        value: "C".into(),
                    },
                    WireTag {
                        name: "track".into(),
                        value: "money".into(),
                    },
                ],
                note: String::new(),
            }],
        };
        let saved = save_file(books, &journal, "main.journal", &request).unwrap();
        assert!(saved.written);
        let text = vault.read_to_string(&main).unwrap();
        assert!(
            text.starts_with("account assets:cash  ; type: C, track: money\n"),
            "{text}"
        );
        // The same request again is against bytes that are gone.
        let again = save_file(books, &journal, "main.journal", &request);
        assert!(matches!(again, Err(ServiceError::Conflict(_))), "{again:?}");
        assert!(matches!(
            save_file(books, &journal, "nope.journal", &request),
            Err(ServiceError::NotFound(_))
        ));
    }

    #[test]
    fn journal_ids_are_shapes_first() {
        assert!(validate_journal_id("a/b.journal").is_ok());
        for bad in ["", "/a", "a/../b", "a\\b", "c:x", "a//b"] {
            assert!(validate_journal_id(bad).is_err(), "{bad}");
        }
        let twice = WireSaveMany {
            files: vec![
                WireFileEdits {
                    journal_id: "a.journal".into(),
                    revision: String::new(),
                    edits: vec![],
                },
                WireFileEdits {
                    journal_id: "a.journal".into(),
                    revision: String::new(),
                    edits: vec![],
                },
            ],
        };
        assert!(check_save_many(&twice).is_err());
        assert!(check_save_many(&WireSaveMany { files: vec![] }).is_err());
    }

    #[test]
    fn an_accounts_file_is_created_and_included_once() {
        let vault =
            Arc::new(MemVault::new().with_file("main.journal", "2026-01-01\n    a  1\n    b\n"));
        let main = vp("main.journal");
        let journal = parse(&*vault, &main);
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        assert!(listing(books, &journal, true, "2026-06-01").can_create_file);
        let created = create_file(books, &journal).unwrap();
        assert_eq!(created.main_journal_id, "main.journal");
        assert!(
            vault
                .read_to_string(&main)
                .unwrap()
                .ends_with("include accounts.journal\n")
        );
        assert!(matches!(
            create_file(books, &journal),
            Err(ServiceError::Conflict(_))
        ));
    }

    #[test]
    fn a_rename_previews_then_applies_against_its_base() {
        let vault: Arc<dyn Vault> = Arc::new(MemVault::new().with_file(
            "main.journal",
            "account fitness:run  ; track: sum\n2026-01-01\n    (fitness:run)  3\n",
        ));
        let main = vp("main.journal");
        let editor = JournalEditor::open_in(Arc::clone(&vault), main.clone()).unwrap();
        let journal = parse(&*vault, &main);
        let books = Books {
            vault: &*vault,
            main: &main,
        };
        let preview = WireRename {
            from: "fitness:run".into(),
            to: "fitness:running".into(),
            base: None,
            apply: false,
        };
        let staged = stage_rename(books, &journal, &editor, &preview).unwrap();
        assert_eq!(staged.body.postings, 1);
        let base = staged.body.base.clone();
        let stale = WireRename {
            base: Some("nope".into()),
            apply: true,
            ..preview
        };
        assert!(matches!(
            stage_rename(books, &journal, &editor, &stale),
            Err(ServiceError::Conflict(_))
        ));
        let apply = WireRename {
            base: Some(base),
            ..stale
        };
        let mut staged = stage_rename(books, &journal, &editor, &apply).unwrap();
        staged.editor.save().unwrap();
        let saved = staged.editor.clone();
        let body = staged.applied(&saved);
        assert_ne!(body.base, "");
        assert!(
            vault
                .read_to_string(&main)
                .unwrap()
                .contains("(fitness:running)")
        );
    }
}
