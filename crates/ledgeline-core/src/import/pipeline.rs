//! The import itself: resolve a plan from a dry-run request, dry-run it
//! through `hledger import`, and commit it, with everything around them (id
//! matching and reconciliation, the alias effect, statement-balance
//! assertions, sorting, the equivalent `hledger` command line).
//!
//! Every host runs this one pipeline. Ledgeline's `/api/import/dry-run` and
//! `/api/import/commit` deserialize [`WireDryRunRequest`] and
//! [`WireCommitRequest`] and call [`run_dry_run`] and [`run_commit`];
//! `ledgeline import` calls them too; and a headless import (bank sync, a
//! watched folder) calls [`headless_dry_run`] and [`headless_commit`], which
//! build the very same requests, so a synced row lands exactly as the same CSV
//! imported by hand would.
//!
//! # Security layers
//!
//! A client names files by handle, never by path. Layer 1 checks each handle's
//! SHAPE ([`super::handles`]); layer 2 resolves a rules or journal id by
//! membership in a set this request scanned; layer 3 confines a CSV
//! destination by canonicalizing its parent ([`resolve_destination`]).
//! hledger's diagnostics name files, and are the most useful thing on the
//! screen when something goes wrong, so they pass through a
//! [`Redactor`](crate::redact::Redactor) that rewrites the paths we know.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::aliases;
use crate::book_import;
use crate::convert::{self, ConvertError, Tabular};
use crate::decimal::{Dec, MAX_RENDER_PLACES};
use crate::edit::Fingerprint;
use crate::edit_wire::BatchEditIn;
use crate::hledger::{Hledger, Invocation, Output};
use crate::hledger_conf;
use crate::journals::JournalTarget;
use crate::location::{JournalLocation, NoLocalPath};
use crate::model::{Journal, Status, Transaction};
use crate::qb_journal::{self, ImportSource, QbJournal};
use crate::redact::Redactor;
use crate::reimport::{self, RowClassification};
use crate::rules::exec::{Conversion, Dedup, ExecError, dedup};
use crate::rules::{self, RulesDoc, RulesPath};
use crate::sort;
use crate::vault::{LocalVault, Revision, Vault, VaultError, VaultPath};

use super::ImportError;
use super::audit::Check;
use super::audit_rows;
use super::details;
use super::engine::{self, CliAliases, ImpliedCosts, NativeInput, WriteStyle};
use super::handles::{quoted, resolve_rules, unresolved, validate_relative_id};
use super::headless::{
    DedupState, HeadlessCommit, HeadlessImport, HeadlessPreview, MAX_UPLOAD_BYTES,
};
use super::host::{EditorGuard, ImportHost, SPREADSHEETS_UNSUPPORTED, bound, set_statuses};
use super::review::{self, StagedPlace, StagedText, WireOverride, WireRecords, WireStagedTxn};
use super::stage::{self, RUN_BARE, RUN_WITH_LATEST, Stage, StageId};

/// Longest accepted statement balance / account string. Both are echoed into
/// error messages and one of them is written into a journal, so both are bounded
/// before they are used.
pub const MAX_FIELD_CHARS: usize = 128;

/// How many status changes / conflicts one response lists individually.
///
/// The lists exist to be read, and nobody reads two thousand of them; a user who
/// reformatted their journal could otherwise turn every row of a year's
/// statement into a conflict entry. The counts beside each list are **not**
/// capped, so the number is always the true one and only the detail is bounded —
/// the same trade `PREVIEW_ROWS` makes. It bounds the reporting only: the status
/// flips a commit actually applies are not capped, because a cap on those would
/// silently leave a statement half-synced.
pub const MAX_ID_REPORTS: usize = 200;

/// How many field disagreements one conflicting row lists. A transaction has a
/// handful of fields and a couple of postings; past that the row is not "a
/// changed amount" but "a different transaction", and the first few say so.
pub const MAX_ID_DIFFS: usize = 8;

/// Wall-clock budget for an `import` or `print` run over a whole statement.
///
/// Longer than [`hledger::DEFAULT_TIMEOUT`](crate::hledger::DEFAULT_TIMEOUT)
/// because a real import parses the target journal as well as the CSV, and a
/// large journal on a cold page cache is legitimately slow. Still finite: the
/// desktop window must not be hostage to a hung child.
pub const IMPORT_TIMEOUT: Duration = Duration::from_secs(120);

/// Wall-clock budget for the two balance verifications, which parse the journal
/// through a pipe and compute one account's running total.
pub const BALANCE_TIMEOUT: Duration = Duration::from_secs(60);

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
pub const IGNORE_ASSERTIONS: &str = "--ignore-assertions";

/// `POST /api/import/dry-run` — the two shapes of the contract, as one type.
///
/// Untagged, so a success serialises as the full object and a failure as exactly
/// `{"ok": false, "stderr": "…"}`. `ok` is the discriminator the client reads;
/// there is no second tag, because a second tag would be a second thing that can
/// disagree with the first.
#[derive(Serialize)]
#[serde(untagged)]
pub enum WireDryRun {
    Proposed(Box<WireProposal>),
    Failed(WireDryRunRefused),
}

/// A dry-run hledger refused: the shared refusal shape, plus the rules
/// revision it was refused under, so an edit that fixes the rules file re-runs
/// it just as an edit to a working one does.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireDryRunRefused {
    #[serde(flatten)]
    pub failed: WireDryRunFailed,
    pub rules_revision: String,
}

/// A dry-run hledger completed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireProposal {
    /// Always `true`.
    pub ok: bool,
    /// hledger's **stdout**, verbatim (paths redacted): valid, re-parseable
    /// journal text. Never scraped for the entries themselves.
    pub entries: String,
    pub count: usize,
    /// hledger's **stderr**, verbatim (paths redacted): the
    /// `would import N new transactions from FILE:` status line.
    pub status: String,
    /// Rows `.latest` dedup would silently drop, or `null` when there is no
    /// dedup state to drop anything.
    pub skipped: Option<WireSkipped>,
    pub balance: Option<WireBalance>,
    /// What the journal's `alias` directives did to *these* entries, or `null`
    /// when none is in force. See [`alias_effect`].
    pub aliases: Option<WireAliasEffect>,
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
    pub cli_command: String,
    /// What matching this statement's rows against the journal by id found, or
    /// `null` when the rules file declares no id. See [`WireIdMatches`].
    ///
    /// Additive and opt-in. `entries`
    /// and `count` above are already net of it — a row the journal demonstrably
    /// holds is not in the proposal this preview shows, and therefore not in the
    /// bytes the commit appends.
    pub id_matches: Option<WireIdMatches>,
    /// Why id matching is off for a statement whose rows DO carry an `id:`
    /// tag: our parser could not read hledger's proposal, and this is its
    /// error. `null` otherwise. A commit of the same import is refused, since
    /// it could not keep already-held rows out.
    pub id_matching_unavailable: Option<String>,
    /// Why `txns` is empty for a proposal that has entries: our parser could
    /// not read it back for review, and this is its error. `null` otherwise.
    pub review_unavailable: Option<String>,
    /// Every transaction in `entries`, in order, in the review queue's row
    /// shape — with the request's overrides applied, while each
    /// one's `fingerprint` is its GENERATED text's, the key an override echoes.
    pub txns: Vec<WireStagedTxn>,
    /// The raw CSV record behind each of `txns`, or `aligned: false`.
    pub records: WireRecords,
    /// How many of the request's overrides were applied — all of them, on a
    /// `200`. `entries` and `txns` already carry them.
    pub overrides: usize,
    /// What [`cli_command`](Self::cli_command) does NOT repeat: `plus N
    /// reviewed edits` when overrides were applied, else `null`.
    pub cli_note: Option<String>,
    /// [`RulesPath::in_play_token`] of the rules file this run read, taken
    /// before hledger ran: the chosen file and everything it `include`s.
    /// `POST /api/import/rules-revision` answers the same token for the files
    /// as they are now, and a client whose run carries a different one is
    /// showing a preview of rules that no longer exist, and runs it again.
    pub rules_revision: String,
    /// What the rules file makes of the check numbers and memos in the file's
    /// own lines, or `null` when it has none, or no lines (a spreadsheet).
    /// It goes over every row the rules read, those the journal has already
    /// among them.
    pub arrival: Option<Check>,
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
pub struct WireAliasEffect {
    /// How many aliases were handed to hledger for this import.
    pub forwarded: usize,
    /// The distinct account renames they caused here, in first-seen order.
    /// **Empty means the aliases matched nothing in this statement**, which is
    /// the UI's cue to stay quiet.
    pub renames: Vec<WireRename>,
    /// Whether this same import, run from a terminal, would come out the same.
    pub cli: WireCliParity,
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
pub struct WireCliParity {
    /// True when a command-line import would write the same accounts.
    pub matches: bool,
    /// The accounts that would differ, command-line answer → Ledgeline's.
    /// Empty when `matches`.
    pub differences: Vec<WireRename>,
    /// The config file in force, relative to the journal's directory — or, when
    /// it sits above that directory, `../hledger.conf` repeated per level. Never
    /// an absolute path, and `null` when there is none.
    pub conf_path: Option<String>,
    /// The config in force is outside the journal's own directory, so Ledgeline
    /// will **report** rather than write there. See [`resolve_conf`].
    pub conf_outside: bool,
    /// A command word the config forces on every hledger invocation, which makes
    /// it break every command the user runs. `null` in the ordinary case.
    pub conf_hijacked_by: Option<String>,
    /// How many of the config's `--alias` options were NOT forwarded to this
    /// import, past `hledger_conf::MAX_CONF_ALIASES`. A terminal applies them,
    /// so a non-zero count is a divergence of its own. `0` in every real case.
    pub conf_unforwarded: usize,
    /// The `--alias` lines the one-click fix would add to the journal's own
    /// `hledger.conf` (the file it writes, whichever config is in force), shown
    /// before it is pressed because the conversion widens what the pattern
    /// matches.
    pub additions: Vec<String>,
    /// Aliases that cannot be expressed in a config file at all, each with the
    /// reason. Reported, never silently dropped.
    pub refusals: Vec<WireConfRefusal>,
    /// Echo this in `POST /api/import/hledger-conf`. Empty string when the file
    /// does not exist yet, which is itself the revision of "no file".
    pub revision: String,
    /// May the fix be offered? False when the config in force is outside the
    /// journal's directory, when the journal's own directory holds something
    /// that is not a regular file, or when editing is disabled.
    pub writable: bool,
}

/// One alias that cannot be written into a config file, and why.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireConfRefusal {
    /// The alias as it reads in the journal.
    pub pattern: String,
    /// Its replacement.
    pub replacement: String,
    /// A closed set the UI may switch on.
    pub reason: &'static str,
    /// The sentence to show.
    pub message: &'static str,
}

/// `POST /api/import/hledger-conf` — what was written.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireConfWritten {
    /// The file, relative to the journal's own directory. Always
    /// `hledger.conf`; carried so the UI never has to spell a path itself.
    pub conf_path: String,
    /// The file did not exist and was created.
    pub created: bool,
    /// The `--alias` lines added. Empty when the config already supplied them.
    pub added: Vec<String>,
    /// The new revision, for a subsequent write.
    pub revision: String,
}

/// One account rewrite an alias performed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRename {
    /// The account the rules file produced.
    pub from: String,
    /// The account the import will actually write.
    pub to: String,
}

/// A dry-run hledger refused. `stderr` is rendered verbatim in a `<pre>` — it
/// carries the `record:` echo that says which row broke, which no paraphrase of
/// ours would.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireDryRunFailed {
    /// Always `false`.
    pub ok: bool,
    pub stderr: String,
}

/// What `.latest` dedup would drop, and from when.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireSkipped {
    pub older_than: String,
    pub count: usize,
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
/// [`reimport`](crate::reimport) for what may and may not follow from a
/// match — in short, an id match may keep a row *out* of an import and may sync
/// a clearing status, and may never do anything else.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireIdMatches {
    /// Rows no transaction in the journal claims. Imported as usual — subject,
    /// still, to hledger's own `.latest` dedup.
    pub new: usize,
    /// Rows the journal already holds, identically. Not imported, not edited.
    pub unchanged: usize,
    /// Rows whose only difference is the clearing status: the authorization
    /// hold that settled. Capped at [`MAX_ID_REPORTS`]; `statusChangedTotal` is
    /// the real number.
    pub status_changed: Vec<WireStatusChange>,
    /// How many there are, whether or not they all fit in the list.
    pub status_changed_total: usize,
    /// Rows the journal holds *differently* in some way a status flip cannot
    /// express. Never imported and **never edited** — this is the hand-edit the
    /// feature exists to protect. Capped at [`MAX_ID_REPORTS`].
    pub conflicting: Vec<WireConflict>,
    /// How many there are, whether or not they all fit in the list.
    pub conflicting_total: usize,
    /// What a commit with `fillDetails` adds to the entries held already, or
    /// added.
    pub fill: WireRowFill,
}

/// What entries imported before are missing of what this statement's rows say
/// now: a check number the rules file has only since learned to read, a memo.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRowFill {
    #[serde(flatten)]
    pub counts: details::Counts,
    /// The entries that gain something. Capped at [`MAX_ID_REPORTS`];
    /// `entries` is the real number.
    pub list: Vec<details::Listed>,
}

/// One clearing status this statement moved.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireStatusChange {
    /// The row id, as the rules file wrote it.
    pub id: String,
    /// What the journal says today: `unmarked`, `pending` or `cleared`.
    pub from: &'static str,
    /// What this statement says.
    pub to: &'static str,
    /// Whether it was actually written.
    ///
    /// Always `false` on a **dry-run**, which previews and writes nothing — the
    /// same rule the rest of this screen follows. On a **commit** it is `false`
    /// only for a transaction that lives outside the file this import writes to:
    /// the flip is confined to `journalId`, the one file this commit writes.
    /// Syncing a status into some other included file would write somewhere this
    /// request had no permission for.
    pub applied: bool,
}

/// One row the journal already holds differently.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireConflict {
    /// The row id, as the rules file wrote it.
    pub id: String,
    /// The journal transaction carrying this id (its tindex), so the client
    /// can show it whole or open it. Valid for the journal generation this
    /// answer was computed against only.
    pub index: u32,
    /// Every disagreement, in field order. Capped at [`MAX_ID_DIFFS`].
    pub diffs: Vec<WireFieldDiff>,
}

/// One field a conflicting row disagrees on.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireFieldDiff {
    /// What disagrees: `date`, `description`, `posting 2 amount`, …
    pub field: String,
    /// What the journal says today.
    pub existing: String,
    /// What this statement proposes.
    pub incoming: String,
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
pub struct WireBalance {
    /// What the user typed, rendered in the commodity and at the scale of
    /// `computed`.
    pub statement: String,
    /// What hledger computed over journal + proposed.
    pub computed: String,
    pub matches: bool,
    /// `statement - computed`, in the same commodity, or `null` when either side
    /// is not a number this engine can subtract (a multi-commodity balance, most
    /// likely).
    pub difference: Option<String>,
}

/// `POST /api/import/commit` — what was written.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireCommit {
    pub csv_written: String,
    pub journal_written: String,
    pub imported: usize,
    pub ordering: WireOrdering,
    /// What matching this statement's rows against the journal by id found, or
    /// `null` when the rules file declares no id. See [`WireIdMatches`]. The
    /// same type the dry-run carries, so one decoder serves both; here its
    /// `statusChanged[].applied` reports what was actually written.
    pub id_matches: Option<WireIdMatches>,
    /// How many overrides the appended transactions carry.
    pub overrides: usize,
    /// How many existing journal transactions `journalEdits` changed, in the
    /// same write.
    pub journal_edited: usize,
    /// The check numbers and memos in the file's own lines, looked for in the
    /// journal as it was saved. As [`WireProposal::arrival`], but the rows this
    /// import didn't add count as skipped.
    pub arrival: Option<Check>,
    /// Why the journal couldn't be looked in, or `null` when it was, or when
    /// the file has nothing to look for. What was imported is written all the
    /// same.
    pub arrival_failed: Option<String>,
}

/// Whether the journal is still in date order after the import, and what a
/// re-sort would move.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireOrdering {
    pub in_order: bool,
    pub moves: Vec<WireMove>,
    /// Transactions the `autoSortJournal` preference's re-sort already moved
    /// (0 when it is off or nothing was out of order). Non-zero means the
    /// imported rows are no longer at the end of the file.
    pub sorted: usize,
}

/// One transaction a re-sort would move.
///
/// Public: Ledgeline's QuickBooks import's per-file ordering report reuses this
/// exact shape rather than growing a second one for the same "what a re-sort
/// would move" fact.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMove {
    pub date: String,
    pub description: String,
    pub from_line: u32,
    pub to_line: u32,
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
pub struct WireSorted {
    pub moved: usize,
}

/// The `dry-run` body, and — with one more field — the `commit` body.
///
/// `deny_unknown_fields`, like the rules save path and for the same reason: the
/// SPA and this server ship in one binary, so strictness costs nothing, and a
/// typo'd key silently meaning "use the default" is exactly how a commit lands
/// somewhere nobody asked for.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireDryRunRequest {
    pub stage_id: String,
    pub rules_id: String,
    pub csv_path: String,
    pub journal_id: String,
    #[serde(default)]
    pub balance: Option<String>,
    #[serde(default)]
    pub balance_account: Option<String>,
    /// Review edits to staged transactions, applied to the
    /// regenerated proposal after a fingerprint check. Absent means none.
    #[serde(default)]
    pub overrides: Vec<WireOverride>,
    /// A sync's private folder outside the books: when set, `csv_path` is a
    /// bare file name in it rather than a path in the books. **Never on the
    /// wire** (`skip`): only a headless import sets it, from a folder the sync
    /// runner made, so no client can name a folder.
    #[serde(skip)]
    pub private_dir: Option<PathBuf>,
}

/// The `commit` body: the dry-run's, plus whether to write the statement balance
/// into the journal as an assertion, plus review edits to EXISTING journal
/// transactions — the batch route's `edits`, applied under the
/// same lock and in the same write as the append.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireCommitRequest {
    #[serde(flatten)]
    pub plan: WireDryRunRequest,
    #[serde(default)]
    pub write_assertion: bool,
    #[serde(default)]
    pub journal_edits: Vec<BatchEditIn>,
    /// Also give the entries this statement's rows were imported as before what
    /// they are missing. In the same write as `journalEdits`.
    #[serde(default)]
    pub fill_details: bool,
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
pub fn plain_field(value: &str, what: &str) -> Result<String, ImportError> {
    let trimmed = value.trim();
    let well_formed = !trimmed.is_empty()
        && trimmed.chars().count() <= MAX_FIELD_CHARS
        && !trimmed.chars().any(char::is_control);
    well_formed.then(|| trimmed.to_string()).ok_or_else(|| {
        ImportError::BadRequest(format!(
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
pub fn argument_field(value: &str, what: &str) -> Result<String, ImportError> {
    let field = plain_field(value, what)?;
    if field.starts_with('-') {
        return Err(ImportError::BadRequest(format!(
            "{} is not a usable {what}: it may not begin with `-`, which hledger would read as an \
             option rather than a name",
            quoted(value)
        )));
    }
    if field.contains(';') {
        return Err(ImportError::BadRequest(format!(
            "{} is not a usable {what}: it may not contain `;`. An account name has no end-of-line \
             comment — it runs to the end of the field — so the `;` would not start one. The \
             journal would gain a real account whose NAME is that entire string, semicolon and \
             note included",
            quoted(value)
        )));
    }
    if field.contains("  ") {
        return Err(ImportError::BadRequest(format!(
            "{} is not a usable {what}: it may not contain two spaces in a row, which is what \
             separates an account name from its amount, so hledger would stop reading the name at \
             them and try to take the rest as a number",
            quoted(value)
        )));
    }
    Ok(field)
}

/// The open journal's storage — its vault and main file — or the `404` that says
/// there is none.
///
/// Answering the ordinary resolution failure — rather than a distinct "no
/// journal open" — keeps every route from distinguishing the two, the same rule
/// `rules_api::document` follows. Taken from ONE snapshot, so the journal a
/// route reasons about and the storage it writes are the same open journal.
pub fn books(
    state: &dyn ImportHost,
    what: &str,
    id: &str,
) -> Result<Arc<JournalLocation>, ImportError> {
    state.books().storage().ok_or_else(|| unresolved(what, id))
}

/// A real filesystem path for `path`, for handing to `hledger` — the
/// only reason this module ever asks for one. Every read and write of the
/// journal tree itself goes through the vault.
pub fn native(location: &JournalLocation, path: &VaultPath) -> Result<PathBuf, ImportError> {
    Ok(location.local_path(path, "importing a statement")?)
}

/// Resolve a `journalId` to the file it names.
///
/// Layer 2, exactly as `Discovery::resolve` is for a rules id: the handle is
/// matched by **string equality against [`crate::journals::targets`]**, which is a
/// projection of the files *this parse actually read*, and then required to be
/// one of the parse's own source files ([`JournalLocation::source_path`]) — so a
/// handle can only ever name a file the include guard already admitted.
///
/// A target the engine flagged as not writable (a symlink, a directory, a file
/// outside the include root) is refused with a `400` rather than a `404`: the
/// handle *did* resolve, and telling the user their journal is a symlink is
/// information they need.
pub fn resolve_journal(
    state: &dyn ImportHost,
    location: &JournalLocation,
    id: &str,
) -> Result<(VaultPath, JournalTarget), ImportError> {
    validate_relative_id(id, "journal id", None)?;
    let snapshot = state.books();
    let target = location
        .targets(&snapshot.journal)
        .into_iter()
        .find(|target| target.id == id)
        .ok_or_else(|| unresolved("journal", id))?;
    if !target.writable {
        return Err(ImportError::BadRequest(format!(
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
pub fn resolve_destination(
    location: &JournalLocation,
    csv_path: &str,
) -> Result<VaultPath, ImportError> {
    validate_relative_id(csv_path, "CSV destination", Some(".csv"))?;
    let root = location.root_dir();
    let candidate = root.join(csv_path).map_err(|error| match error {
        // Windows refuses such a name while parsing; say why, as a create would.
        crate::vault::VaultPathError::NotPortable { .. } => not_portable_csv(&error),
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
        Ok(Some(_)) => Err(ImportError::BadRequest(format!(
            "{} cannot be written: a CSV destination must be a regular file, not a symlink, a \
             directory or a device",
            quoted(csv_path)
        ))),
    }
}

/// The refusal of a new CSV name Windows could not hold.
pub fn not_portable_csv(error: &crate::vault::VaultPathError) -> ImportError {
    ImportError::BadRequest(format!("{error}. Choose another name for the CSV."))
}

/// A sync's private destination: `name` (a bare `.csv` file name) in `dir`,
/// a folder the sync runner made outside the books. The folder is trusted (no
/// client names it); the name is still checked on shape, so it is one file
/// directly in it. Answers the folder as a vault, the file in it, and its
/// real path for hledger.
pub fn private_destination(
    dir: &Path,
    name: &str,
) -> Result<(Arc<dyn Vault>, VaultPath, PathBuf), ImportError> {
    validate_relative_id(name, "CSV destination", Some(".csv"))?;
    if name.contains('/') {
        return Err(unresolved("CSV destination", name));
    }
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(dir));
    let path = VaultPath::new(name).map_err(|_| unresolved("CSV destination", name))?;
    let local = vault
        .local_path(&path)
        .ok_or_else(|| unresolved("CSV destination", name))?;
    Ok((vault, path, local))
}

/// Resolve a `stageId` through the staging area — see [`super::stage`].
pub fn resolve_stage(
    state: &dyn ImportHost,
    raw: &str,
) -> Result<std::sync::Arc<Stage>, ImportError> {
    StageId::parse(raw)
        .and_then(|id| state.stages().get(&id))
        .ok_or_else(|| {
            ImportError::NotFound(format!(
                "{} is not a staged upload this server is holding; drop the file again",
                quoted(raw)
            ))
        })
}

/// The `hledger.conf` in force for this journal, if there is one.
///
/// "In force" is hledger's own answer ([`hledger_conf::locate_conf_for`]), with
/// one narrowing: the search starts at the **journal's** directory rather than
/// the process's working directory, because a server process's working
/// directory is an accident of how it was launched while the journal's
/// directory is where a user runs hledger for these books. Then each parent,
/// then `~/.hledger.conf`, then the XDG file — the same locator Settings ›
/// hledger config reads, so the two always agree about which file this is.
pub struct ConfInForce {
    /// A client-safe handle for the wire: `hledger.conf`, `../hledger.conf`
    /// repeated per level above the journal's directory, `~/.hledger.conf`, or
    /// the XDG file's `~`-relative name. Never an absolute path.
    pub id: String,
    /// It is not the journal's own `hledger.conf`, so this alias fix reads it
    /// and will not write it (Settings › hledger config does).
    pub outside: bool,
    /// The `--alias` values it gives an import, general section then `[import]`,
    /// up to [`hledger_conf::MAX_CONF_ALIASES`].
    pub aliases: Vec<String>,
    /// How many more it declares past that cap, which a terminal applies and
    /// this import does not.
    pub unforwarded: usize,
    /// A command word it forces on every hledger invocation, if it forces one.
    pub hijacked_by: Option<String>,
}

/// Find and read the config file in force, if any.
///
/// One that is there and cannot be read (it isn't UTF-8, say) is an error, not
/// a config we do not have: its aliases would silently not apply and the import
/// would post to the accounts they rename. `hledger import` stops there too.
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
pub fn conf_in_force(
    location: &JournalLocation,
    user: &hledger_conf::UserConfDirs,
) -> Result<Option<ConfInForce>, ImportError> {
    let Some(located) =
        hledger_conf::locate_conf_for(&**location.vault(), &location.root_dir(), user)
    else {
        return Ok(None);
    };
    let text = match located.read(&**location.vault()) {
        Ok(text) => text,
        // Removed since it was found.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(ImportError::unless_not_downloaded(
                &error,
                ImportError::BadRequest(String::new()),
            )
            .with_message(format!(
                "{} is hledger's config file for these books, and {}. Until then its account \
                 aliases can't be applied, so Ledgeline stopped here.",
                located.handle(),
                hledger_conf::read_problem(&error)
            )));
        }
    };
    let (aliases, unforwarded) = hledger_conf::forwarded(hledger_conf::alias_arguments(
        &text,
        hledger_conf::IMPORT_COMMAND,
    ));
    Ok(Some(ConfInForce {
        id: located.handle(),
        outside: located.origin != (hledger_conf::ConfOrigin::Ledger { levels: 0 }),
        aliases,
        unforwarded,
        hijacked_by: hledger_conf::hijacks_command(&text),
    }))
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
pub struct ConfTarget {
    /// Where it is in the journal's vault.
    pub path: VaultPath,
    /// The wire handle. Always `hledger.conf`.
    pub id: String,
    pub text: String,
    pub exists: bool,
    /// A fingerprint of the bytes, or `""` for a file that does not exist. The
    /// empty string is a real revision — "there was nothing here" — and a write
    /// that echoes it is refused if a file has appeared since.
    pub revision: String,
    pub writable: bool,
    /// What was read — identity and raw bytes' fingerprint — for the write.
    /// `None` when nothing was read.
    pub read: Option<Revision>,
}

pub fn resolve_conf(location: &JournalLocation) -> ConfTarget {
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
    let Some(directory) = crate::parse::confine(&**location.vault(), &root, &root) else {
        return absent(root, false);
    };
    let Ok(path) = directory.child(hledger_conf::CONF_NAME) else {
        return absent(root, false);
    };
    // Guard 3.
    match location
        .vault()
        .read_pinned(&path, Some(hledger_conf::MAX_CONF_BYTES))
    {
        Ok((bytes, read)) => match hledger_conf::decode(bytes) {
            Ok(text) => ConfTarget {
                revision: Fingerprint::of_bytes(text.as_bytes()).token(),
                id: hledger_conf::CONF_NAME.to_string(),
                exists: true,
                writable: true,
                text,
                path,
                read: Some(read),
            },
            // Not UTF-8: hledger can't read it, and writing it back decoded
            // would damage it.
            Err(_) => ConfTarget {
                exists: true,
                ..absent(path, false)
            },
        },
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
    pub fn missing(&self, declared: &[aliases::Forwarded]) -> (Vec<String>, Vec<WireConfRefusal>) {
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
pub struct AliasArguments {
    /// From `hledger.conf`. Exactly what a plain command-line hledger applies.
    pub conf: Vec<String>,
    /// What this import is given: `conf`, then the journal's own aliases.
    pub merged: Vec<String>,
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
    pub fn merge(journal: Vec<String>, conf: Vec<String>) -> Self {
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
    pub fn identical_to_conf(&self) -> bool {
        self.merged == self.conf
    }
}

/// Run an invocation, mapping a transport failure (spawn, timeout) to a `500`.
///
/// A NON-ZERO EXIT IS NOT AN ERROR HERE. hledger exits non-zero for a failed
/// check, a rules error and a balance assertion, all of which are answers this
/// module reports rather than failures it hides.
pub fn run(invocation: Invocation, what: &str) -> Result<Output, ImportError> {
    invocation
        .run()
        .map_err(|error| ImportError::Internal(format!("could not {what}: {error}")))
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
pub enum ImportRun {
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
pub fn import_invocation(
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
pub fn appended_text(entries: &str) -> String {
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
pub fn in_journal_terminator(before: &[u8], text: &str) -> String {
    crate::edit::with_line_terminator(text, crate::edit::dominant_line_terminator(before))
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
/// anywhere in this codebase to quote for. `crate::aliases::forward`
/// has already refused any alias carrying a control character or exceeding its
/// length caps, and bounded how many there may be.
pub fn alias_flags(aliases: &[String]) -> Vec<std::ffi::OsString> {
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
pub fn count_transactions(text: &str) -> Option<usize> {
    crate::parse_journal(text, "proposed")
        .ok()
        .map(|journal| journal.transactions.len())
}

/// The integer in a status line like `would import 3 new transactions from …`.
///
/// The fallback for [`count_transactions`], and only the fallback: scraping a
/// human-readable line is precisely what the stdout/stderr split exists to avoid,
/// but reporting `0` for a successful import because our parser tripped over an
/// entry would be worse.
pub fn reported_count(stderr: &str, verb: &str) -> Option<usize> {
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
///
/// # Why the account is anchored and escaped
///
/// hledger reads an account argument as a case-insensitive regular expression.
/// `assets:Bank (Chase)` would match nothing, and `assets:bank` its
/// subaccounts too, so the balance read back could be another account's.
/// `^NAME$` is the account itself, as the assertion a commit writes checks it.
///
/// # Errors
/// hledger couldn't be run, or the books have no account of that name
/// ([`require_account`]).
pub fn verify_balance(
    hledger: &Hledger,
    root: &Path,
    proposed: &str,
    account: &str,
) -> Result<Option<String>, ImportError> {
    let output = run(
        hledger
            .invoke(["-f", "-", "balance"])
            .arg(format!("^{}$", regex::escape(account)))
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
    // no account answers `Some("0")`, which is that account's true balance
    // once the books are known to have it.
    if !output.success() {
        return Ok(None);
    }
    if let Some(balance) = balance_from_csv(&output.stdout_lossy(), account) {
        return Ok(Some(balance));
    }
    let listed = run(
        hledger
            .invoke(["-f", "-", "accounts"])
            .stdin(concatenated(root, proposed).into_bytes())
            .timeout(BALANCE_TIMEOUT),
        "list the accounts",
    )?;
    if !listed.success() {
        return Ok(None);
    }
    require_account(listed.stdout_lossy().lines(), account)?;
    Ok(Some("0".to_string()))
}

/// Refuse `account` unless it is one of `known`, the accounts declared or
/// posted to: a misspelt name has no balance, which would read as zero. The
/// refusal suggests the account it was probably meant to be when only one
/// ends with, or else contains, what was typed.
///
/// An account that holds lots is posted to as `ACCOUNT:{…}`, so it counts too.
///
/// # Errors
/// [`ImportError::BadRequest`] naming the account.
fn require_account<'a>(
    known: impl IntoIterator<Item = &'a str>,
    account: &str,
) -> Result<(), ImportError> {
    let known: BTreeSet<&str> = known
        .into_iter()
        .map(|name| name.split_once(":{").map_or(name, |(base, _)| base))
        .collect();
    if known.contains(account) {
        return Ok(());
    }
    let typed = account.to_lowercase();
    let only = |like: &dyn Fn(&str) -> bool| {
        let mut found = known.iter().filter(|name| like(&name.to_lowercase()));
        found.next().filter(|_| found.next().is_none())
    };
    let hint = only(&|name| name.ends_with(&typed))
        .or_else(|| only(&|name| name.contains(&typed)))
        .map(|name| format!("; did you mean {name}?"))
        .unwrap_or_default();
    Err(ImportError::BadRequest(format!(
        "the books have no account {} to check the statement balance against{hint}",
        quoted(account),
    )))
}

/// [`verify_balance`] on whichever engine the plan runs.
///
/// On the native engine the question is answered by core over the journal as
/// it will stand: the whole tree, read from the root, with `proposed` appended
/// to the target exactly as a commit appends it, lots processed as hledger
/// processes them on every read. A tree that doesn't read, an entry that
/// doesn't balance or an assertion that fails is "not known" (`None`), as
/// hledger's non-zero exit is.
///
/// # Errors
/// The target can't be read, hledger couldn't be run, or the books have no
/// account of that name ([`require_account`]).
pub fn plan_balance(
    plan: &Plan,
    proposed: &str,
    account: &str,
) -> Result<Option<String>, ImportError> {
    match &plan.engine {
        PlanEngine::Hledger(hledger) => {
            verify_balance(hledger, &plan.root_journal, proposed, account)
        }
        PlanEngine::Native(_) => Ok(match native_tree(plan, proposed)? {
            Ok(journal) if tree_problem(&journal).is_none() => {
                match engine::account_balance(&journal, account) {
                    Some(balance) => Some(balance),
                    None => {
                        let posted = journal.transactions.iter().flat_map(|txn| &txn.postings);
                        let declared = journal.accounts.iter().map(|decl| &decl.name);
                        require_account(
                            posted
                                .map(|posting| &posting.account)
                                .chain(declared)
                                .map(|name| name.0.as_str()),
                            account,
                        )?;
                        Some("0".to_string())
                    }
                }
            }
            _ => None,
        }),
    }
}

/// What `hledger check` would refuse in the tree with `extra` appended to the
/// target, natively: a journal that doesn't read, an entry that doesn't
/// balance, a balance assertion that fails. `None` when it holds.
///
/// # Errors
/// The target can't be read.
pub fn native_check(plan: &Plan, extra: &str) -> Result<Option<String>, ImportError> {
    Ok(match native_tree(plan, extra)? {
        Ok(journal) => tree_problem(&journal),
        Err(problem) => Some(problem),
    })
}

/// The journal tree as it will stand once `extra` is appended to the
/// plan's target, read from the root through the vault (so `include`s, and
/// each file's own directives, read as they will), with lots processed.
/// The inner `Err` is the parser's complaint.
fn native_tree(
    plan: &Plan,
    extra: &str,
) -> Result<Result<Arc<crate::model::Journal>, String>, ImportError> {
    let mut overrides = std::collections::HashMap::new();
    let appended = appended_text(extra);
    if !appended.is_empty() {
        let vault = plan.location.vault();
        let text = read_text(&**vault, &plan.target_path).map_err(journal_unreadable)?;
        overrides.insert(
            plan.target_path.clone(),
            format!(
                "{text}{}",
                in_journal_terminator(text.as_bytes(), &appended)
            ),
        );
    }
    Ok(plan
        .location
        .reparse(&overrides)
        .map(|journal| crate::lots::apply_shared(&Arc::new(journal)))
        .map_err(|error| error.to_string()))
}

/// The first thing `hledger check` refuses in `journal`, if anything: an
/// unbalanced entry, then a failed balance assertion.
fn tree_problem(journal: &crate::model::Journal) -> Option<String> {
    match crate::parse::check_transaction_balances(journal) {
        Err(error) => return Some(error.to_string()),
        Ok(unbalanced) => {
            if let Some(problem) = unbalanced.first() {
                return Some(problem.message());
            }
        }
    }
    match crate::assertions::check_balance_assertions(journal) {
        Err(error) => Some(error.to_string()),
        Ok(failures) => failures.first().map(ToString::to_string),
    }
}

/// The single journal handed to hledger on stdin: the **root** journal by
/// absolute `include`, then the proposed entries. See [`verify_balance`].
///
/// The root is written as `dunce::simplified` spells it: on Windows the
/// canonical root is a `\\?\C:\…` verbatim path, which hledger would echo into
/// every diagnostic it prints about the tree.
pub fn concatenated(root: &Path, proposed: &str) -> String {
    format!(
        "include {}\n\n{proposed}\n",
        dunce::simplified(root).display()
    )
}

/// `account`'s balance out of `hledger balance -O csv` output. Its row by
/// exact name: hledger's match ignores case.
///
/// CSV rather than the human table so nothing here is scraping prose, and
/// `--no-total` so the only rows are accounts. `None` when it has no row: a
/// balance of zero, or no such account.
pub fn balance_from_csv(csv: &str, account: &str) -> Option<String> {
    let name = format!("\"{}\",", account.replace('"', "\"\""));
    csv.lines()
        .find_map(|line| line.strip_prefix(&name))
        .map(|balance| balance.trim().trim_matches('"').to_string())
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
pub struct Amount {
    /// Everything before the numeral with the sign removed: `$`, `€`, or empty.
    pub prefix: String,
    /// Everything after the numeral: ` USD`, or empty.
    pub suffix: String,
    pub negative: bool,
    /// The numeral as written, digit-group separators included.
    pub number: String,
}

impl Amount {
    /// The value, exactly. `None` only when the numeral overflows the engine's
    /// exact decimal.
    pub fn value(&self) -> Option<Dec> {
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
    pub fn has_commodity(&self) -> bool {
        !self.prefix.is_empty() || !self.suffix.is_empty()
    }

    /// `text` wrapped in THIS amount's commodity: `$` around `2945.05`.
    pub fn wrap(&self, text: &str) -> String {
        format!("{}{text}{}", self.prefix, self.suffix)
    }
}

/// One money string as an [`Amount`], or `None` when it is not one amount.
pub fn split_amount(text: &str) -> Option<Amount> {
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
pub fn is_numeric(c: char) -> bool {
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
pub fn is_anglo_numeral(number: &str) -> bool {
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
pub fn render_money_at(value: Dec, places: u32) -> String {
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
pub fn reconcile(statement: &str, computed: Option<String>) -> WireBalance {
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

/// Both homes an account alias can live in — the `hledger.conf` in force and
/// the journal's own `alias` directives — and the `--alias` arguments they
/// give an invocation that reads a CSV. See [`AliasArguments::merge`] for why
/// the config's come first.
///
/// # Errors
/// As [`conf_in_force`]: a config file that is there and cannot be read.
pub fn alias_sources(
    state: &dyn ImportHost,
    location: &JournalLocation,
) -> Result<(Option<ConfInForce>, Vec<aliases::Forwarded>, AliasArguments), ImportError> {
    let conf = conf_in_force(location, state.hledger_conf_dirs())?;
    let declared = aliases::forward(&state.books().journal);
    let arguments = AliasArguments::merge(
        declared
            .iter()
            .filter_map(|alias| alias.argument().map(str::to_string))
            .collect(),
        conf.as_ref()
            .map(|conf| conf.aliases.clone())
            .unwrap_or_default(),
    );
    Ok((conf, declared, arguments))
}

/// The `--alias` arguments every invocation that reads a CSV gets, for a
/// caller outside the import's [`Plan`] (the Journal view's rule preview).
///
/// # Errors
/// As [`alias_sources`].
pub fn csv_aliases(
    state: &dyn ImportHost,
    location: &JournalLocation,
) -> Result<Vec<String>, ImportError> {
    alias_sources(state, location).map(|(_, _, arguments)| arguments.merged)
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
pub struct Plan {
    /// The engine this plan's runs go to: chosen once, so a dry run and its
    /// commit, and every measurement beside them, use the same one.
    pub engine: PlanEngine,
    pub staged: std::sync::Arc<Stage>,
    /// The open journal's storage, from the same snapshot every handle was
    /// resolved against.
    pub location: Arc<JournalLocation>,
    /// [`target`](Self::target) in the vault: what the journal append and its
    /// roll-back, the assertion and the status flips read and write.
    pub target_path: VaultPath,
    /// [`destination`](Self::destination) in
    /// [`destination_vault`](Self::destination_vault): where the CSV is
    /// written, and the directory whose `.latest.NAME` is consulted.
    pub destination_path: VaultPath,
    /// The vault the CSV and its dedup state live in: the books' own, or a
    /// sync's private folder outside them ([`WireDryRunRequest::private_dir`]).
    pub destination_vault: Arc<dyn Vault>,
    /// The file this import appends to — the WRITE destination, and nothing
    /// else. It is a fragment of a larger journal in every layout but the
    /// single-file one, so it is never the thing to compute a balance over.
    pub target: PathBuf,
    /// The journal Ledgeline was opened with: the root of the `include` tree the
    /// target is part of. This is what balances and assertions are reckoned
    /// against — see [`verify_balance`].
    pub root_journal: PathBuf,
    pub rules: PathBuf,
    /// The chosen rules file, as discovery handed it back: what
    /// [`RulesPath::in_play_token`] is taken from.
    pub rules_file: RulesPath,
    /// The chosen rules file's own `skip`, read from the file at resolve time.
    ///
    /// It is a number the user wrote against their **raw download**, and the
    /// conversion moved the header out from under it, so every copy of the CSV
    /// hledger reads on this plan is padded back into that frame —
    /// [`convert::align_to_skip`] argues why, and why the alternative is a
    /// silent import of nothing. Resolved once, here, for the same reason
    /// [`aliases`](Self::aliases) is: the dry-run and the commit must not be
    /// able to disagree about it.
    pub skip: u32,
    /// The chosen rules file as it was read at resolve time: the source of
    /// [`skip`](Self::skip), of the rule-file suggestions, of the `fields` list the rule builder scopes a matcher by, and of
    /// the document a rule preview appends to.
    pub rules_doc: RulesDoc,
    pub destination: PathBuf,
    /// The destination's bare file name — what the staged copy is named, and what
    /// `.latest.NAME` is keyed to.
    pub csv_name: String,
    /// Every `--alias` this import gets, and where each came from.
    ///
    /// Resolved once, here, so the dry-run and the commit cannot be handed
    /// different sets — see [`import_invocation`].
    pub aliases: AliasArguments,
    /// Every `alias` the journal declares, forwarded or refused — the input the
    /// one-click config fix is computed from. Kept beside the arguments because
    /// writing a config line needs the pattern and replacement apart, which an
    /// assembled `OLD=NEW` argument has already joined.
    pub declared: Vec<aliases::Forwarded>,
    /// The `hledger.conf` in force at or above the journal's own directory,
    /// up to the vault root.
    pub conf: Option<ConfInForce>,
    pub redactor: Redactor,
}

impl Plan {
    /// Resolve every handle in `request`, in the order that puts the cheapest
    /// refusals first.
    pub fn resolve(
        state: &dyn ImportHost,
        request: &WireDryRunRequest,
    ) -> Result<Self, ImportError> {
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
            .ok_or_else(|| ImportError::from(NoLocalPath::new("importing a statement")))?;
        // Read ONCE: the skip and the document describe the same bytes. `skip` is first-one-wins, which `RulesDoc::settings`
        // already knows. An unreadable file (or one past the scan's size cap,
        // which `read_text` re-applies) reads as empty: skip 0, no padding —
        // and the import fails on hledger's terms a moment later.
        let rules_text = rules_file.read_text().unwrap_or_default();
        let rules_doc = RulesDoc::parse(&rules_text);
        let skip = rules_doc.settings().skip.map_or(0, |setting| setting.value);
        let (destination_vault, destination_path, destination) = match &request.private_dir {
            None => {
                let path = resolve_destination(&location, &request.csv_path)?;
                let local = native(&location, &path)?;
                (Arc::clone(location.vault()), path, local)
            }
            Some(dir) => private_destination(dir, &request.csv_path)?,
        };
        let csv_name = destination_path
            .file_name()
            .map(str::to_string)
            .ok_or_else(|| unresolved("CSV destination", &request.csv_path))?;
        // Sequencing rule 1, second half. Resolved here for the reason `skip`
        // and `aliases` are: the dry-run and the commit must not be able to
        // disagree about whether the dedup state applies.
        refuse_unusable_dedup_state(
            &*destination_vault,
            &destination_path,
            &csv_name,
            &request.csv_path,
        )?;
        // Both homes an account alias can live in — see `AliasArguments::merge`
        // for why the config's come first.
        let (conf, declared, aliases) = alias_sources(state, &location)?;
        let engine = PlanEngine::choose(state, &staged, &rules, &csv_name, skip, &aliases.merged)?;

        let redactor = request
            .private_dir
            .iter()
            .fold(Redactor::default(), |redactor, dir| {
                redactor.hide_prefix(dir)
            })
            .hide(&target, &request.journal_id)
            .hide(&rules, &request.rules_id)
            .hide(&destination, &request.csv_path)
            // Covers `root_journal` too: it lives in this directory, and the
            // balance verifications put its absolute path into hledger's stdin,
            // so hledger's own diagnostics quote it back.
            .hide_prefix(&root_dir)
            .hide_prefix(&state.temp_dir());
        // hledger echoes its own argv[0] in a usage dump — which is what an
        // unrecognised flag produces — and under Nix that is a store path.
        let redactor = match &engine {
            PlanEngine::Hledger(hledger) => redactor.hide(hledger.path(), "hledger"),
            PlanEngine::Native(_) => redactor,
        };
        Ok(Self {
            engine,
            staged,
            location,
            target_path,
            destination_path,
            destination_vault,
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
    pub fn latest_dir(&self) -> (&dyn Vault, VaultPath) {
        (
            &*self.destination_vault,
            self.destination_path.parent().unwrap_or_default(),
        )
    }

    /// The key the parsed journal records the target under
    /// (`Transaction::source_file`) — what a transaction is matched against to
    /// ask "is it in the file this import writes?".
    pub fn target_key(&self) -> PathBuf {
        self.location.key(&self.target_path)
    }

    /// The root journal's own handle, relative to the journal's own directory.
    ///
    /// It is by construction a file IN that directory (the directory is defined
    /// as its parent), so the handle is its file name — the same string
    /// [`crate::journals::targets`] derives for it. Only [`cli_argv`] needs it, to
    /// decide whether `--root-journal` has to be said at all.
    pub fn root_journal_id(&self) -> Option<&str> {
        self.root_journal.file_name().and_then(|name| name.to_str())
    }
}

/// Which engine a [`Plan`] runs on. See [`super::engine`].
pub enum PlanEngine {
    /// Ledgeline's rules engine, with the staged statement already read
    /// through the rules (before aliases), or the engine's refusal of it.
    Native(Box<NativePlan>),
    /// hledger: the user asked for it, or the rules use something the native
    /// engine doesn't run and this desktop has hledger.
    Hledger(Hledger),
}

/// A plan on the native engine.
pub struct NativePlan {
    /// The staged statement read through the rules file: every transaction,
    /// deduplicated by nothing, aliases not applied yet. Read once, since
    /// every run of the plan reads the same bytes with the same rules. `Err`
    /// is the engine's message, which a dry run shows as the import's
    /// failure.
    pub conversion: Result<Conversion, ExecError>,
    /// How the proposal is written for the target journal.
    pub style: WriteStyle,
    /// How an entry balanced by two commodities is written.
    pub costs: ImpliedCosts,
}

/// The host's hledger, unless the books include a file Ledgeline didn't read
/// ([`Journal::unsafe_for_hledger`]), when they were opened or on disk now: an
/// import on hledger reads the books, and would run a command in those rules.
fn usable_hledger(state: &dyn ImportHost) -> Option<Hledger> {
    let books = state.books();
    if books.raw.unsafe_for_hledger().is_some() {
        return None;
    }
    let hledger = state.hledger().ok()?;
    books
        .storage()
        .is_none_or(|at| {
            crate::Journal::on_disk_is_safe_for_hledger(at.vault().as_ref(), at.main())
        })
        .then_some(hledger)
}

impl PlanEngine {
    /// Choose the engine for a plan: hledger when the user asked for it;
    /// otherwise the native engine, unless it doesn't run these rules (or
    /// aliases) and this host has an hledger to hand them to.
    ///
    /// # Errors
    /// hledger was asked for and isn't usable; the stage can't be read.
    pub fn choose(
        state: &dyn ImportHost,
        staged: &Stage,
        rules: &Path,
        csv_name: &str,
        skip: u32,
        aliases: &[String],
    ) -> Result<Self, ImportError> {
        // A preference for hledger with none usable imports natively, as
        // every other reader of the preference does (`engine::choose_print`).
        if state.engine_preference() == engine::EnginePreference::Hledger
            && let Some(hledger) = usable_hledger(state)
        {
            return Ok(Self::Hledger(hledger));
        }
        let bytes = staged.aligned_bytes(skip).map_err(stage_failed)?;
        let conversion = engine::convert(
            &NativeInput {
                data: Path::new(csv_name),
                bytes: &bytes,
                rules,
                converted: true,
            },
            &mut engine::read_from_disk,
        )
        .and_then(|conversion| CliAliases::parse(aliases).map(|_| conversion));
        Ok(Self::native_or_fallback(state, conversion))
    }

    /// The native engine with `conversion`, or hledger when the engine
    /// refused something it doesn't run and the host has one.
    pub fn native_or_fallback(
        state: &dyn ImportHost,
        conversion: Result<Conversion, ExecError>,
    ) -> Self {
        if let Err(error) = &conversion
            && error.unsupported
            && let Some(hledger) = usable_hledger(state)
        {
            return Self::Hledger(hledger);
        }
        Self::Native(Box::new(NativePlan {
            conversion,
            style: WriteStyle::of(&state.books().raw),
            costs: state.implied_costs(),
        }))
    }

    /// The resolved hledger, when this plan runs on it.
    pub fn hledger(&self) -> Option<&Hledger> {
        match self {
            Self::Hledger(hledger) => Some(hledger),
            Self::Native(_) => None,
        }
    }

    /// Who speaks in an error from this engine: `hledger said` or
    /// `Ledgeline's rules engine said`.
    pub fn said(&self) -> &'static str {
        match self {
            Self::Hledger(_) => "hledger said",
            Self::Native(_) => "the rules engine said",
        }
    }
}

/// Which import state a proposal is made against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    /// The destination's state, as a dry run sees it (hledger reads a copy
    /// of the staged CSV with the state carried beside it).
    WithState,
    /// No state at all: every row the rules file reads.
    Bare,
    /// The destination itself, as a commit reads it once the CSV is written.
    AtDestination,
}

/// One proposal: what `hledger import --dry-run` answers, from either engine.
pub struct Proposed {
    /// Whether the engine produced one. When it didn't, `status` is why.
    pub ok: bool,
    /// The proposed entries as journal text, each followed by a blank line.
    pub entries: String,
    /// The status line (`would import 3 new transactions from bank.csv:`), or
    /// the engine's error.
    pub status: String,
}

impl Proposed {
    fn failed(error: &ExecError) -> Self {
        Self {
            ok: false,
            entries: String::new(),
            status: error.to_string(),
        }
    }

    fn from_output(output: &Output) -> Self {
        Self {
            ok: output.success(),
            entries: output.stdout_lossy(),
            status: output.stderr_lossy(),
        }
    }
}

/// Propose the import of `plan`'s statement against `run`'s state, with
/// `aliases`: the step the preview, the dedup and alias measurements, the
/// preflights and the commit share, so they cannot disagree.
///
/// # Errors
/// The staged copy can't be made, the state beside the destination can't be
/// read, or hledger couldn't be run at all. An engine's refusal is a
/// [`Proposed`] with `ok: false`, not an error.
pub fn propose(plan: &Plan, against: Run, aliases: &[String]) -> Result<Proposed, ImportError> {
    match &plan.engine {
        PlanEngine::Hledger(hledger) => {
            let (vault, dir) = plan.latest_dir();
            let copy = match against {
                Run::WithState => Some(
                    plan.staged
                        .run(
                            RUN_WITH_LATEST,
                            &plan.csv_name,
                            Some((vault, &dir)),
                            plan.skip,
                        )
                        .map_err(stage_failed)?,
                ),
                Run::Bare => Some(
                    plan.staged
                        .run(RUN_BARE, &plan.csv_name, None, plan.skip)
                        .map_err(stage_failed)?,
                ),
                Run::AtDestination => None,
            };
            let csv = copy.as_deref().unwrap_or(&plan.destination);
            let output = run(
                import_invocation(
                    hledger,
                    &plan.target,
                    &plan.rules,
                    csv,
                    aliases,
                    ImportRun::Preview,
                ),
                "run the import preview",
            )?;
            Ok(Proposed::from_output(&output))
        }
        PlanEngine::Native(native) => {
            let conversion = match &native.conversion {
                Ok(conversion) => conversion,
                Err(error) => return Ok(Proposed::failed(error)),
            };
            let before = match against {
                Run::Bare => dedup::State::default(),
                Run::WithState | Run::AtDestination => native_state(plan, conversion.dedup)?,
            };
            native_proposal(plan, native, conversion, &before, aliases)
        }
    }
}

/// `conversion` imported against the state `before` with `aliases`, written
/// out as the native engine's proposal.
fn native_proposal(
    plan: &Plan,
    native: &NativePlan,
    conversion: &Conversion,
    before: &dedup::State,
    aliases: &[String],
) -> Result<Proposed, ImportError> {
    let fresh = dedup::fresh(conversion, before);
    let aliases = match CliAliases::parse(aliases) {
        Ok(aliases) => aliases,
        Err(error) => return Ok(Proposed::failed(&error)),
    };
    let mut kept = Vec::new();
    for (txn, fresh) in conversion.journal.transactions.iter().zip(&fresh) {
        if !*fresh {
            continue;
        }
        let mut txn = txn.clone();
        for posting in &mut txn.postings {
            match aliases.apply(&posting.account.0) {
                Ok(account) => posting.account.0 = account,
                Err(error) => return Ok(Proposed::failed(&error)),
            }
        }
        kept.push(txn);
    }
    let count = kept.len();
    let plural = if count == 1 { "" } else { "s" };
    Ok(Proposed {
        ok: true,
        entries: engine::render_entries(&kept, &native.style, native.costs),
        status: format!(
            "would import {count} new transaction{plural} from {}:",
            plan.csv_name
        ),
    })
}

/// [`propose`] against the destination's state, on the native engine, with
/// the plan's rules file read as `rules_text` instead (a rule being tried
/// out). Files it includes are still read from beside the real one, so an
/// `include` resolves as it will once the rule is saved.
///
/// # Errors
/// The plan runs on hledger, which reads rules files from disk; or as
/// [`propose`].
pub fn propose_with_rules(plan: &Plan, rules_text: &str) -> Result<Proposed, ImportError> {
    let PlanEngine::Native(native) = &plan.engine else {
        return Err(ImportError::Internal(
            "a rules text can only be tried on the native engine".to_string(),
        ));
    };
    let bytes = plan.staged.aligned_bytes(plan.skip).map_err(stage_failed)?;
    let mut read = |path: &Path| {
        if path == plan.rules {
            Ok(rules_text.to_string())
        } else {
            engine::read_from_disk(path)
        }
    };
    let conversion = engine::convert(
        &NativeInput {
            data: Path::new(&plan.csv_name),
            bytes: &bytes,
            rules: &plan.rules,
            converted: true,
        },
        &mut read,
    );
    let conversion = match conversion {
        Ok(conversion) => conversion,
        Err(error) => return Ok(Proposed::failed(&error)),
    };
    native_proposal(
        plan,
        native,
        &conversion,
        &native_state(plan, conversion.dedup)?,
        &plan.aliases.merged,
    )
}

/// The import state beside the destination, as the native engine reads it for
/// rules that go by `by`.
///
/// # Errors
/// A state file is there but can't be used: the same refusal
/// [`refuse_unusable_dedup_state`] gives, since going ahead without it would
/// treat every row as new. The file `by` goes by has a line that isn't one of
/// its entries: hledger refuses that too.
pub fn native_state(plan: &Plan, by: Dedup) -> Result<dedup::State, ImportError> {
    let (vault, dir) = plan.latest_dir();
    let read = |state: stage::Latest, file: String| match state {
        stage::Latest::Absent => Ok(None),
        stage::Latest::Present(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| unusable_state(&file, "is not text", &plan.csv_name)),
        stage::Latest::Unusable(reason) => Err(unusable_state(&file, reason, &plan.csv_name)),
    };
    let state = dedup::State {
        latest: read(
            stage::latest_state(vault, &dir, &plan.csv_name),
            stage::latest_name(&plan.csv_name),
        )?,
        seen: read(
            stage::seen_state(vault, &dir, &plan.csv_name),
            stage::seen_name(&plan.csv_name),
        )?,
    };
    dedup::check(by, &state).map_err(|bad| broken_state(&bad, &plan.csv_name))?;
    Ok(state)
}

/// The `409` for a line of an import state file that can't be read.
fn broken_state(bad: &dedup::BadLine, csv: &str) -> ImportError {
    let (file, entry) = match bad.file {
        dedup::StateFile::Latest => (stage::latest_name(csv), "a date"),
        dedup::StateFile::Seen => (stage::seen_name(csv), "a date, a space and an id"),
    };
    ImportError::Conflict(format!(
        "{} records which rows of {} have already been imported, and line {} of it isn't {entry}: \
         {}. Going ahead could import a row again, so nothing was done. Correct or delete that \
         line, or move the file aside to start this statement's de-duplication over.",
        quoted(&file),
        quoted(csv),
        bad.line,
        quoted(&bad.text),
    ))
}

/// The `409` for an import state file that is there but can't be used.
fn unusable_state(file: &str, reason: &str, csv: &str) -> ImportError {
    ImportError::Conflict(format!(
        "{} records which rows of {} have already been imported, and it {reason}. Going ahead \
         without it would treat every row as new, so nothing was done. Inspect that file, or \
         move it aside to start this statement's de-duplication over.",
        quoted(file),
        quoted(csv),
    ))
}

/// Record that every row of the statement has been imported: hledger's
/// `--catchup`, or the native engine writing `.latest`/`.seen` beside the
/// destination itself, in the same format.
///
/// `Ok(None)` when it landed; `Ok(Some(why))` when it didn't, for the caller
/// to roll back on.
///
/// # Errors
/// hledger couldn't be run at all.
pub fn catch_up(plan: &Plan) -> Result<Option<String>, ImportError> {
    match &plan.engine {
        PlanEngine::Hledger(hledger) => {
            let output = run(
                import_invocation(
                    hledger,
                    &plan.target,
                    &plan.rules,
                    &plan.destination,
                    &plan.aliases.merged,
                    ImportRun::Catchup,
                ),
                "record which rows have been imported",
            )?;
            Ok((!output.success()).then(|| {
                crate::import::tool_output_tail(&plan.redactor.apply(&output.stderr_lossy()))
            }))
        }
        PlanEngine::Native(native) => {
            let conversion = match &native.conversion {
                Ok(conversion) => conversion,
                Err(error) => return Ok(Some(error.to_string())),
            };
            let before = match native_state(plan, conversion.dedup) {
                Ok(before) => before,
                Err(error) => return Ok(Some(error.to_string())),
            };
            let after = dedup::after(conversion, &before);
            let (vault, dir) = plan.latest_dir();
            let mut files = [
                (
                    stage::latest_name(&plan.csv_name),
                    &before.latest,
                    &after.latest,
                ),
                (stage::seen_name(&plan.csv_name), &before.seen, &after.seen),
            ];
            // The file written first, then the one the rules no longer use
            // removed, so an interruption never leaves neither.
            files.sort_by_key(|(_, _, now)| now.is_none());
            for (file, was, now) in files {
                if now.is_none() && was.is_some() {
                    // The file just written is the one these rules read, so
                    // one that can't be removed doesn't undo the import.
                    if let Ok(path) = dir.child(&file)
                        && let Err(error) = vault.remove_file(&path)
                    {
                        eprintln!(
                            "ledgeline: {file} is no longer used and could not be removed: {}",
                            error.kind()
                        );
                    }
                    continue;
                }
                let Some(now) = now.as_ref().filter(|now| Some(*now) != was.as_ref()) else {
                    continue;
                };
                let Ok(path) = dir.child(&file) else {
                    return Ok(Some(format!("{} is not a usable file name", quoted(&file))));
                };
                if let Err(error) = vault.write_atomic(&path, now.as_bytes()) {
                    return Ok(Some(format!(
                        "{} could not be written: {}",
                        quoted(&file),
                        error.kind()
                    )));
                }
            }
            Ok(None)
        }
    }
}

/// The whole of `dry-run`, synchronously.
pub fn run_dry_run(
    state: &dyn ImportHost,
    request: &WireDryRunRequest,
) -> Result<WireDryRun, ImportError> {
    let plan = Plan::resolve(state, request)?;
    // Before hledger reads the rules, so an edit landing during the run makes
    // this token stale rather than the preview silently newer than it.
    let rules_revision = plan.rules_file.in_play_token();
    plan.staged
        .remember_rules(&request.rules_id, &plan.rules_file);

    let proposed = propose(&plan, Run::WithState, &plan.aliases.merged)?;
    if !proposed.ok {
        return Ok(WireDryRun::Failed(WireDryRunRefused {
            failed: WireDryRunFailed {
                ok: false,
                stderr: plan.redactor.apply(&proposed.status),
            },
            rules_revision,
        }));
    }

    // The engine's proposal, verbatim — and therefore literally the bytes
    // `commit` will append. Nothing re-renders it in between; see `run_commit`.
    let Proposed {
        entries: proposal,
        status,
        ..
    } = proposed;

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
                    ImportError::BadRequest(
                        "a statement balance needs the account it is a balance OF".to_string(),
                    )
                })?;
            // The ROOT, not the file being written: the balance the user is
            // reconciling against their statement is the tree's, and in a split
            // layout the target holds only part of it. See `verify_balance`.
            let computed = plan_balance(&plan, entries, &account)?;
            Ok::<_, ImportError>(reconcile(&statement, computed))
        })
        .transpose()?;

    let arrival = arrival(
        &plan,
        bare.as_ref()
            .map_or(proposal.as_str(), |bare| bare.entries.as_str()),
    );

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
        aliases: alias_effect(&plan, &proposal)?,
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
        txns: match (reviewed.staged.as_ref(), state.review_view()) {
            (Some(staged), Some(view)) => {
                review::wire_txns(&view, staged, Some(&plan.rules_doc), StagedPlace::Csv)
            }
            _ => Vec::new(),
        },
        records: records_for(&plan, reviewed.staged.as_ref()),
        overrides: request.overrides.len(),
        cli_note: cli_note(cli.reviewed_edits),
        rules_revision,
        arrival,
    })))
}

/// An import's proposal with a request's review overrides applied:
/// the text to show and append, how many transactions it holds, and the
/// staged editor the rows are read from.
pub struct Reviewed {
    /// `None` only when our parser cannot read hledger's proposal, which leaves
    /// nothing to review — and is refused outright if there were overrides.
    pub staged: Option<StagedText>,
    pub text: String,
    pub count: usize,
    /// Why `staged` is `None`: our parser's error reading the proposal, which
    /// a preview reports instead of showing an empty review queue.
    pub unavailable: Option<String>,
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
pub fn reviewed(
    state: &dyn ImportHost,
    entries: &str,
    count: usize,
    overrides: &[WireOverride],
) -> Result<Reviewed, ImportError> {
    review::check_override_count(overrides.len())?;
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
    let edits = review::csv_edits(&staged, overrides);
    // A `replace` op's amounts take the OPEN journal's styles, as the batch
    // route's do.
    staged.apply(&edits, &state.books().raw)?;
    Ok(Reviewed {
        count: staged.len(),
        text: staged.text(),
        staged: Some(staged),
        unavailable: None,
    })
}

/// The raw CSV record behind each staged transaction. On the native engine
/// each transaction of the plan's conversion knows its record's line; on
/// hledger it is one more `hledger print -O json` over a copy of the CSV
/// aligned as the dry run's was, with the same rules file and aliases. See
/// [`review::align_records`].
pub fn records_for(plan: &Plan, staged: Option<&StagedText>) -> WireRecords {
    let fields = plan
        .rules_doc
        .settings()
        .fields
        .map(|setting| setting.value);
    let canonical = std::fs::read_to_string(plan.staged.data()).unwrap_or_default();
    let printed = staged.and_then(|_| match &plan.engine {
        PlanEngine::Native(native) => {
            let conversion = native.conversion.as_ref().ok()?;
            let aliases = CliAliases::parse(&plan.aliases.merged).ok()?;
            review::printed_from_conversion(conversion, &aliases)
        }
        PlanEngine::Hledger(hledger) => {
            let csv = plan.staged.aligned(plan.skip).ok()?;
            let json = print_json(hledger, &csv, &plan.rules, &plan.aliases.merged)?;
            review::printed_from_json(&json)
        }
    });
    review::align_records(
        printed.as_deref(),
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
pub fn cli_note(reviewed_edits: usize) -> Option<String> {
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
pub fn bare_proposal(plan: &Plan) -> Result<Option<BareProposal>, ImportError> {
    let (vault, dir) = plan.latest_dir();
    let Some(marker) = stage::latest_marker(vault, &dir, &plan.csv_name) else {
        return Ok(None);
    };
    let bare = propose(plan, Run::Bare, &plan.aliases.merged)?;
    if !bare.ok {
        return Ok(None);
    }
    Ok(Some(BareProposal {
        marker,
        entries: bare.entries,
        status: bare.status,
    }))
}

/// What every row of this statement would import into, ignoring `.latest`.
pub struct BareProposal {
    /// The newest date `.latest` records — what rows are being hidden *from*.
    pub marker: String,
    /// The proposal: every row the rules file proposes, deduped by nothing.
    pub entries: String,
    /// The status line, for the count fallback [`reported_count`] reads.
    pub status: String,
}

/// What matching this statement's rows against the journal by id turned up, and
/// the proposal with the rows the journal already holds taken out of it.
pub struct IdReconciliation {
    /// `entries`, minus every row whose id the journal already carries. When
    /// nothing was removed this is `entries` byte for byte — see
    /// [`reimport::retain_new`].
    pub entries: String,
    /// How many transactions that leaves: the `count` a preview reports and the
    /// `imported` a commit reports.
    pub count: usize,
    /// Rows whose only difference is the clearing status, in proposal order.
    pub flips: Vec<StatusFlip>,
    /// Rows no transaction in the journal claims.
    pub new: usize,
    /// Rows the journal already holds, identically.
    pub unchanged: usize,
    /// Rows the journal holds differently, in proposal order: the row's id and
    /// every disagreement, both **raw**. Kept whole and untreated —
    /// [`IdReconciliation::wire`] is the one place that redacts and clips for a
    /// response body, so the count beside the list is always the true one and
    /// there is a single place to check the hygiene was applied.
    pub conflicting: Vec<(String, crate::model::Tindex, Vec<reimport::FieldDiff>)>,
    /// Rows `.latest` hides from the proposal that the journal already holds
    /// by id — what [`skipped_by_dedup`] must not report as missing.
    pub held_behind_latest: usize,
    /// Every row this statement proposes, for [`rows_missing`].
    pub rows: Vec<Transaction>,
    /// What the entries held already are missing.
    pub missing: Vec<details::Found>,
    /// The first [`MAX_ID_REPORTS`] of them that can be filled in, to show.
    pub listed: Vec<details::Listed>,
}

/// What `journal`'s entries are missing of `rows`, those with the same ids. Only
/// one in `target`, the file an import writes to, can be filled in.
fn rows_missing(journal: &Journal, rows: &[Transaction], target: &Path) -> Vec<details::Found> {
    let index = reimport::build_index(journal, reimport::ID_TAG);
    rows.iter()
        .filter_map(|row| {
            let id = reimport::id_of(row, reimport::ID_TAG)?;
            let (entry, 1) = index.get(id)? else {
                return None;
            };
            let missing = details::missing(entry, row, None);
            (!missing.is_empty() || !missing.kept.is_empty()).then(|| details::Found {
                ids: vec![id.to_string()],
                index: entry.index,
                missing,
                editable: entry.source_file == target,
            })
        })
        .collect()
}

/// One clearing status this statement moved.
pub struct StatusFlip {
    /// The row id, as the rules file wrote it.
    pub id: String,
    /// What the journal says today.
    pub from: &'static str,
    /// What this statement says.
    pub to: &'static str,
    /// The status to write.
    pub new_status: Status,
    /// Whether the transaction lives in the file this import writes to, which is
    /// the only file a flip is ever applied in. See
    /// [`WireStatusChange::applied`].
    pub in_target: bool,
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
    pub fn wire(&self, redactor: &Redactor, applied: bool) -> WireIdMatches {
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
            fill: WireRowFill {
                counts: details::Counts::of(&self.missing),
                list: self.listed.clone(),
            },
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
pub fn reconcile_ids(
    state: &dyn ImportHost,
    plan: &Plan,
    entries: &str,
    bare: Option<&BareProposal>,
) -> IdOutcome {
    let unavailable = |text: &str, error: crate::ParseError| {
        if mentions_id_tag(text) || mentions_id_tag(entries) {
            IdOutcome::Unavailable(error.to_string())
        } else {
            IdOutcome::Off
        }
    };
    let proposed = match crate::parse_journal(entries, "proposed") {
        Ok(proposed) => proposed,
        Err(error) => return unavailable(entries, error),
    };
    // Parsed only when it is a DIFFERENT text: with no `.latest` beside the CSV
    // the two runs produce the same proposal and there is nothing to re-read.
    let dedup_free = match bare {
        Some(bare) => match crate::parse_journal(&bare.entries, "proposed") {
            Ok(journal) => Some(journal),
            Err(error) => return unavailable(&bare.entries, error),
        },
        None => None,
    };
    let classified = dedup_free
        .as_ref()
        .map_or(&proposed.transactions, |journal| &journal.transactions);

    let snapshot = state.books();
    // As written: a posting a rule or lot tracking adds is not in the file, so
    // a row already imported would look changed.
    let index = reimport::build_index(&snapshot.raw, reimport::ID_TAG);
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
    let held = |txns: &[crate::model::Transaction]| {
        txns.iter()
            .filter(|txn| {
                reimport::id_of(txn, reimport::ID_TAG).is_some_and(|id| index.get(id).is_some())
            })
            .count()
    };
    let held_behind_latest = dedup_free.as_ref().map_or(0, |journal| {
        held(&journal.transactions).saturating_sub(held(&proposed.transactions))
    });
    let missing = rows_missing(&snapshot.raw, classified, &plan.target_key());
    IdOutcome::Matched(IdReconciliation {
        entries: kept.into_owned(),
        count,
        flips,
        new,
        unchanged,
        conflicting,
        held_behind_latest,
        listed: missing
            .iter()
            .filter(|found| found.is_filled())
            .filter_map(|found| {
                let (entry, _) = index.get(found.ids.first()?)?;
                Some(found.listed(entry, &|text| reported(&plan.redactor, text)))
            })
            .take(MAX_ID_REPORTS)
            .collect(),
        missing,
        rows: classified.clone(),
    })
}

/// What [`reconcile_ids`] made of a proposal.
pub enum IdOutcome {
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
    pub fn matched(&self) -> Option<&IdReconciliation> {
        match self {
            Self::Matched(ids) => Some(ids),
            Self::Off | Self::Unavailable(_) => None,
        }
    }

    /// Why id matching is off for a proposal that carries ids, if it is.
    pub fn unavailable(&self) -> Option<&str> {
        match self {
            Self::Unavailable(reason) => Some(reason),
            Self::Off | Self::Matched(_) => None,
        }
    }

    /// A commit's refusal when id matching is unavailable: importing anyway
    /// would append, again, every row the journal already holds by id.
    pub fn refuse_unavailable(
        &self,
        redactor: &Redactor,
        journal_id: &str,
    ) -> Result<(), ImportError> {
        match self.unavailable() {
            None => Ok(()),
            Some(reason) => Err(ImportError::BadRequest(format!(
                "nothing was imported into {}: the rows carry an id: tag, but Ledgeline could \
                 not read the proposed entries to check which of them the journal already holds, \
                 so importing could duplicate them. They could not be read: {}",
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
pub fn mentions_id_tag(text: &str) -> bool {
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
/// does so through [`set_statuses`] —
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
pub fn apply_status_flips(
    state: &dyn ImportHost,
    plan: &Plan,
    ids: Option<&IdReconciliation>,
) -> Result<(), ImportError> {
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
        return Err(ImportError::Internal(format!(
            "the import landed, but the journal could not be re-read to sync {pending} cleared \
             status(es): {}. Run the same import again to retry them — an id match means nothing \
             will be imported twice.",
            plan.redactor.apply(&error.to_string())
        )));
    }
    let target = plan.target_key();
    set_statuses(state, &move |journal| {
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
pub fn reported(redactor: &Redactor, value: &str) -> String {
    clipped(&redactor.apply(value))
}

/// [`reported`]'s length bound, on its own so it can be tested as itself.
pub fn clipped(value: &str) -> String {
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
pub fn skipped_by_dedup(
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
pub fn alias_effect(plan: &Plan, entries: &str) -> Result<Option<WireAliasEffect>, ImportError> {
    if plan.aliases.merged.is_empty() {
        return Ok(None);
    }
    // In process on the native engine (the plan's conversion with other
    // aliases); one more `--dry-run` each on hledger.
    let propose = |aliases: &[String]| -> Result<Option<String>, ImportError> {
        let proposed = propose(plan, Run::WithState, aliases)?;
        Ok(proposed.ok.then_some(proposed.entries))
    };

    let bare = propose(&[])?;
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
        propose(&plan.aliases.conf)?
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
pub fn cli_parity(plan: &Plan, differences: Vec<WireRename>) -> WireCliParity {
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
pub fn conf_additions(
    declared: &[aliases::Forwarded],
    present: &[String],
) -> (Vec<String>, Vec<WireConfRefusal>) {
    let mut additions: Vec<String> = Vec::new();
    let mut refusals: Vec<WireConfRefusal> = Vec::new();
    for alias in declared {
        // Only aliases that reach an import at all. One refused by
        // `crate::aliases` (an `end aliases` closed it, it is empty)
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
pub fn renames_between(before: &str, after: &str) -> Vec<(String, String)> {
    /// Enough to see what is happening, few enough to render. A statement with
    /// more distinct accounts than this has a rules file problem, not an alias
    /// one.
    const MAX_RENAMES: usize = 50;
    let read = |text: &str| crate::parse_journal(text, "proposed").ok();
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
pub fn refuse_unusable_dedup_state(
    vault: &dyn Vault,
    destination: &VaultPath,
    csv_name: &str,
    handle: &str,
) -> Result<(), ImportError> {
    let dir = destination.parent().unwrap_or_default();
    match stage::latest_state(vault, &dir, csv_name) {
        stage::Latest::Absent | stage::Latest::Present(_) => Ok(()),
        stage::Latest::Unusable(reason) => Err(unusable_state(
            &stage::latest_name(csv_name),
            reason,
            handle,
        )),
    }
}

/// A `500` for a staging-area I/O failure, with the error's own sentence.
///
/// `std::fs` errors render as a fixed phrase plus the OS code (`Permission
/// denied (os error 13)`) and never carry the path they were about, and the
/// staging area's own errors are sentences it wrote for the user (a dedup state
/// file it cannot read, and why). Both are what a person needs to act on; the
/// bare [`std::io::ErrorKind`] alone (`other error`, `invalid data`) is not.
pub fn stage_failed(error: std::io::Error) -> ImportError {
    ImportError::Internal(format!(
        "this upload could not be prepared for import: {error}"
    ))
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
pub fn run_commit(
    state: &dyn ImportHost,
    request: &WireCommitRequest,
) -> Result<WireCommit, ImportError> {
    let plan = Plan::resolve(state, &request.plan)?;
    // The review edits to EXISTING journal transactions, checked
    // as the batch route checks them — and every index must name a transaction
    // the journal holds — before anything is written.
    crate::edit_wire::check_edits(&request.journal_edits)?;
    review::check_override_count(request.plan.overrides.len())?;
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

    // A broken import state stops the import here, before the CSV is written.
    if let PlanEngine::Native(native) = &plan.engine
        && let Ok(conversion) = &native.conversion
    {
        native_state(&plan, conversion.dedup)?;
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
    plan.destination_vault
        .write_atomic(&plan.destination_path, csv.as_bytes())
        .map_err(|error| {
            ImportError::Internal(format!(
                "{} could not be written: {}. Nothing else was changed.",
                quoted(&request.plan.csv_path),
                error.kind()
            ))
        })?;

    let vault = plan.location.vault();
    // The journal as this commit found it, PINNED: its identity and bytes. Every
    // journal write below insists on finding the file exactly as this commit
    // last left it, so a symlink swapped in during the hledger runs is refused
    // rather than followed, and an edit the user saved in that window is
    // reported as a conflict rather than overwritten with `before + appended`.
    let (before, pin) = vault
        .read_pinned(&plan.target_path, None)
        .map_err(|error| journal_unreadable(error.into()))?;
    let proposed = propose(&plan, Run::AtDestination, &plan.aliases.merged)?;
    if !proposed.ok {
        return Err(ImportError::BadRequest(format!(
            "the import failed and nothing was added to {}. {}:\n{}",
            quoted(&request.plan.journal_id),
            plan.engine.said(),
            crate::import::tool_output_tail(&plan.redactor.apply(&proposed.status))
        )));
    }
    // The same one step the dry-run route ran, from the same `Plan` — which is
    // what makes the preview the bytes.
    let proposal = proposed.entries;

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
                .or_else(|| reported_count(&proposed.status, "would import"))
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
    let fills =
        ids.filter(|ids| request.fill_details && ids.missing.iter().any(details::Found::is_filled));
    let mut held = if request.journal_edits.is_empty() && fills.is_none() {
        None
    } else {
        let fill = |journal: &Journal| {
            fills.map_or_else(Vec::new, |ids| {
                rows_missing(journal, &ids.rows, &plan.target_key())
            })
        };
        Some(save_journal_edits(state, &request.journal_edits, &fill)?)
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
                    VaultError::Changed { .. } => ImportError::Conflict(format!(
                        "{} changed on disk while the import was being prepared, so nothing was \
                     added to it. The CSV was saved; reload and import again.",
                        quoted(&request.plan.journal_id),
                    )),
                    other => ImportError::Internal(format!(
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

    // The import state, in hledger's format: `--catchup` on hledger, written
    // by the native engine itself otherwise. Either is byte-identical to what
    // a writing `hledger import` leaves behind, repeated same-date lines
    // included.
    let complaint = catch_up(&plan).unwrap_or_else(|error| Some(error.to_string()));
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
    let sorted = if state.auto_sort_journal() {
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
    let reopened = state.reopen_editor();
    if let Some(Err(error)) = &reopened {
        eprintln!("ledgeline: the journal could not be re-read after an import: {error}");
    }
    let saved = match reopened {
        Some(Ok(())) => Ok(state.books().raw),
        Some(Err(error)) => Err(error.to_string()),
        // No editor to have read it.
        None => plan
            .location
            .reparse(&HashMap::new())
            .map(Arc::new)
            .map_err(|error| error.to_string()),
    };
    let (arrival, arrival_failed) = match arrival_in(&plan, &reviewed.text, saved) {
        Ok(check) => (check, None),
        Err(why) => (None, Some(plan.redactor.apply(&why))),
    };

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
        arrival,
        arrival_failed,
    })
}

/// The check numbers and memos of `plan`'s statement, looked for in `entries`,
/// what the import would add. `None` when the file has none to look for, or the
/// entries can't be read back.
fn arrival(plan: &Plan, entries: &str) -> Option<Check> {
    let rows = plan.staged.rows()?;
    let entries = crate::parse_journal(entries, "arrival").ok()?.transactions;
    worth_saying(audit_rows::check(rows, &entries))
}

/// [`arrival`] once `entries` are written, in those of them that `saved`, the
/// journal read again, has in the file they went to.
///
/// # Errors
/// Why there is nothing to compare with: the journal or the entries can't be
/// read, or the entries aren't there.
fn arrival_in(
    plan: &Plan,
    entries: &str,
    saved: Result<Arc<Journal>, String>,
) -> Result<Option<Check>, String> {
    let Some(rows) = plan.staged.rows() else {
        return Ok(None);
    };
    let ours = crate::parse_journal(entries, "arrival").map_err(|error| error.to_string())?;
    let ours: HashSet<(&str, &str)> = ours
        .transactions
        .iter()
        .map(|txn| (txn.date.as_str(), txn.description.as_str()))
        .collect();
    let saved = saved?;
    let file = plan.location.key(&plan.target_path);
    let written: Vec<&Transaction> = saved
        .transactions
        .iter()
        .filter(|txn| ours.contains(&(txn.date.as_str(), txn.description.as_str())))
        .filter(|txn| txn.source_file == file)
        .collect();
    if written.is_empty() && !ours.is_empty() {
        return Err("the new entries aren't in the journal".to_string());
    }
    Ok(worth_saying(audit_rows::check(rows, written)))
}

/// `check`, unless the file had nothing to look for.
fn worth_saying(check: Check) -> Option<Check> {
    (check.check_numbers.in_file + check.notes.in_file > 0).then_some(check)
}

/// Every index in `edits` (an import's `journalEdits`) names a transaction
/// the journal holds, or a `404` — checked before anything is written.
pub fn check_journal_edit_indices(
    state: &dyn ImportHost,
    edits: &[BatchEditIn],
) -> Result<(), ImportError> {
    let snapshot = state.books();
    let transactions = &snapshot.raw.transactions;
    edits.iter().map(BatchEditIn::index).try_for_each(|index| {
        transactions
            .iter()
            .any(|txn| txn.index == index)
            .then_some(())
            .ok_or_else(|| ImportError::NotFound(format!("no transaction with index {}", index.0)))
    })
}

/// The commit's override check, before anything is written: the proposal the
/// dry run would regenerate right now, with the overrides applied (and
/// discarded). See [`run_commit`].
pub fn preflight_overrides(
    state: &dyn ImportHost,
    plan: &Plan,
    request: &WireDryRunRequest,
) -> Result<(), ImportError> {
    let proposed = propose(plan, Run::WithState, &plan.aliases.merged)?;
    // A refusal here is the real import's refusal too, and it says so better.
    if !proposed.ok {
        return Ok(());
    }
    let proposal = proposed.entries;
    let bare = bare_proposal(plan)?;
    let outcome = reconcile_ids(state, plan, &proposal, bare.as_ref());
    let entries = outcome
        .matched()
        .map_or(proposal.as_str(), |ids| ids.entries.as_str());
    reviewed(state, entries, 0, &request.overrides).map(|_| ())
}

/// The commit's journal-edit check, before anything is written: every
/// fingerprint still current, every index there. Cheap — no op is built.
pub fn preflight_journal_edits(
    state: &dyn ImportHost,
    edits: &[BatchEditIn],
) -> Result<(), ImportError> {
    let guard = state.lock_editor()?;
    let editor = guard.as_ref().ok_or_else(crate::import::editing_disabled)?;
    let indices: Vec<_> = edits.iter().map(BatchEditIn::index).collect();
    for (edit, current) in edits.iter().zip(editor.transaction_fingerprints(&indices)) {
        crate::edit_wire::check_fingerprint(edit, current.as_ref())?;
    }
    Ok(())
}

/// The review edits a commit saved, and what it takes to take them back: the
/// editor lock (held, so nobody edits between the save and the append), and
/// each edited file's bytes from before.
pub struct HeldEdits<'a> {
    pub guard: EditorGuard<'a>,
    pub undo: Vec<(VaultPath, Vec<u8>)>,
    pub vault: Arc<dyn Vault>,
}

impl HeldEdits<'_> {
    /// Whether the edits rewrote `path`.
    pub fn touched(&self, path: &VaultPath) -> bool {
        self.undo.iter().any(|(edited, _)| edited == path)
    }

    /// The import landed: re-read the editor from disk (it has not seen the
    /// append) and let go of it.
    pub fn release(mut self, state: &dyn ImportHost) -> Result<(), ImportError> {
        state.resync_from_disk(&mut self.guard)
    }

    /// Something after the save failed: put every edited file back, pinned to
    /// what the save wrote (so an edit made since is never overwritten), and
    /// re-read the editor. Returns what could not be put back.
    pub fn undo(mut self, state: &dyn ImportHost) -> Vec<String> {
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
        let _ = state.resync_from_disk(&mut self.guard);
        failed
    }
}

/// Apply and save an import's `journalEdits` — the batch
/// route's edits — keeping the editor locked for the rest of the commit. Then,
/// in the same save, what `fill` says the entries of the journal it is given
/// are missing.
pub fn save_journal_edits<'a>(
    state: &'a dyn ImportHost,
    edits: &[BatchEditIn],
    fill: &dyn Fn(&Journal) -> Vec<details::Found>,
) -> Result<HeldEdits<'a>, ImportError> {
    let mut guard = state.lock_editor()?;
    let editor = bound(&mut guard)?;
    // In memory, all or nothing: on any error the editor is unchanged.
    crate::edit_wire::apply_edits(editor, edits)?;
    let filled: Vec<details::Found> = fill(editor.journal())
        .into_iter()
        .filter(details::Found::is_filled)
        .collect();
    let indices: Vec<_> = filled.iter().map(|entry| entry.index).collect();
    let batch: Vec<_> = editor
        .transaction_fingerprints(&indices)
        .into_iter()
        .zip(filled)
        .filter_map(|(print, entry)| Some((entry.index, print?, entry.missing.ops)))
        .collect();
    if !batch.is_empty()
        && let Err(error) = editor.apply_batch(&batch)
    {
        state.resync_from_disk(&mut guard)?;
        return Err(error.into());
    }
    let vault = Arc::clone(editor.vault());
    let undo = editor
        .dirty_sources()
        .into_iter()
        .map(|path| {
            let (bytes, _) = vault.read_pinned(&path, None).map_err(|error| {
                ImportError::Internal(format!(
                    "a file the review edits change could not be read: {}; nothing was written",
                    error.kind()
                ))
            })?;
            Ok((path, bytes))
        })
        .collect::<Result<Vec<_>, ImportError>>();
    let undo = match undo {
        Ok(undo) => undo,
        Err(error) => {
            state.resync_from_disk(&mut guard)?;
            return Err(error);
        }
    };
    // Re-syncs from disk itself on a failed save, which writes nothing.
    state.save_and_publish(&mut guard)?;
    Ok(HeldEdits { guard, undo, vault })
}

/// `error`, after putting back any review edits `held` saved — saying so when
/// they could not all be put back.
pub fn undone(
    state: &dyn ImportHost,
    held: &mut Option<HeldEdits<'_>>,
    error: ImportError,
) -> ImportError {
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
pub fn catchup_failed(
    plan: &Plan,
    request: &WireDryRunRequest,
    before: &[u8],
    current: &Revision,
    complaint: &str,
) -> ImportError {
    let said = plan.engine.said();
    match plan
        .location
        .vault()
        .replace(&plan.target_path, before, current)
    {
        Ok(_) => ImportError::Internal(format!(
            "the import was undone because the rows it took could not be recorded as imported. \
             {} is exactly as it was; {} was saved; {said}:\n{complaint}",
            quoted(&request.journal_id),
            quoted(&request.csv_path),
        )),
        Err(error) => ImportError::Internal(format!(
            "the rows this import took could not be recorded as imported, and {} could not be put \
             back ({}). The entries ARE in the journal and the de-duplication marker was NOT \
             updated, so importing {} again would add them a second time — check the end of the \
             journal before you do; {said}:\n{complaint}",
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
pub fn read_text_pinned(
    vault: &dyn Vault,
    path: &VaultPath,
) -> std::io::Result<(String, Revision)> {
    let (bytes, revision) = vault.read_pinned(path, None)?;
    let text = String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    Ok((text, revision))
}

/// [`read_text_pinned`] without the revision.
pub fn read_text(vault: &dyn Vault, path: &VaultPath) -> std::io::Result<String> {
    read_text_pinned(vault, path).map(|(text, _)| text)
}

/// A `500` for a journal we could not read back. Only the kind, never the path.
pub fn journal_unreadable(error: std::io::Error) -> ImportError {
    // A journal whose file provider has not downloaded it (iCloud Drive) is a
    // retryable `503` that says so, not an unexplained `500`.
    ImportError::unless_not_downloaded(
        &error,
        ImportError::Internal(format!("the journal could not be read: {}", error.kind())),
    )
}

/// The statement balance and the account it is a balance of, both validated, or
/// `None` when this request carried no balance at all.
pub fn assertion_fields(
    request: &WireDryRunRequest,
) -> Result<Option<(String, String)>, ImportError> {
    let (Some(statement), Some(account)) = (&request.balance, &request.balance_account) else {
        return Ok(None);
    };
    Ok(Some((
        plain_field(statement, "statement balance")?,
        argument_field(account, "balance account")?,
    )))
}

/// The newest transaction date in `text`, as our own parser reads it.
pub fn newest_date(text: &str) -> Option<String> {
    crate::parse_journal(text, "journal")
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
pub fn assertion_lines(
    date: &str,
    account: &str,
    statement: &Amount,
    computed: Option<&Amount>,
) -> Result<String, ImportError> {
    let commodity = if statement.has_commodity() {
        statement
    } else {
        computed.ok_or_else(|| {
            ImportError::BadRequest(
                "Ledgeline could not tell which currency this balance is in, so it did not write \
                 an assertion: that account has no balance to take one from. An \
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
pub fn plan_assertion(
    plan: &Plan,
    request: &WireDryRunRequest,
    proposed: &str,
) -> Result<Option<String>, ImportError> {
    let Some((statement, account)) = assertion_fields(request)? else {
        return Ok(None);
    };
    let text =
        read_text(&**plan.location.vault(), &plan.target_path).map_err(journal_unreadable)?;
    let date = newest_date(&format!("{text}\n{proposed}")).ok_or_else(|| {
        ImportError::BadRequest(
            "a balance assertion needs at least one transaction to be dated after".to_string(),
        )
    })?;
    let typed = split_amount(&statement).ok_or_else(|| {
        ImportError::BadRequest(format!(
            "{} is not a balance Ledgeline can assert: it must be one amount, written with `.` for \
             the decimal point",
            quoted(&statement)
        ))
    })?;
    let computed = plan_balance(plan, proposed, &account)?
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
pub fn check_assertion(
    plan: &Plan,
    proposed: &str,
    assertion: &str,
) -> Result<Option<String>, ImportError> {
    let hledger = match &plan.engine {
        PlanEngine::Hledger(hledger) => hledger,
        PlanEngine::Native(_) => {
            return Ok(native_check(plan, &format!("{proposed}\n{assertion}"))?
                .map(|problem| plan.redactor.apply(&problem)));
        }
    };
    let output = run(
        hledger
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
pub fn preflight_assertion(plan: &Plan, request: &WireDryRunRequest) -> Result<(), ImportError> {
    if assertion_fields(request)?.is_none() {
        return Ok(());
    }
    let proposed = propose(plan, Run::WithState, &plan.aliases.merged)?;
    // A refused dry run means the real import is about to refuse for the same
    // reason, and its message is the one that names the offending row.
    // Nothing has been written either way, so let it speak.
    if !proposed.ok {
        return Ok(());
    }
    let entries = proposed.entries;
    let Some(assertion) = plan_assertion(plan, request, &entries)? else {
        return Ok(());
    };
    match check_assertion(plan, &entries, &assertion)? {
        None => Ok(()),
        Some(stderr) => Err(ImportError::BadRequest(format!(
            "the statement balance does not match what this import would produce, so NOTHING was \
             written — not the CSV, not the journal. {}:\n{}",
            plan.engine.said(),
            crate::import::tool_output_tail(&stderr)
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
pub fn write_assertion(
    plan: &Plan,
    request: &WireDryRunRequest,
    current: &Revision,
) -> Result<(), ImportError> {
    let Some(assertion) = plan_assertion(plan, request, "")? else {
        return Ok(());
    };
    if let Some(stderr) = check_assertion(plan, "", &assertion)? {
        return Err(ImportError::BadRequest(format!(
            "the statement balance does not match the journal, so no assertion was written. The \
             import itself was applied. {}:\n{}",
            plan.engine.said(),
            crate::import::tool_output_tail(&stderr)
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
            VaultError::Changed { .. } => ImportError::Conflict(
                "the journal changed on disk after the import landed, so the balance assertion \
                 was not written. The import itself was applied."
                    .to_string(),
            ),
            other => ImportError::Internal(format!(
                "the balance assertion could not be written: {}. The import itself was applied.",
                other.kind()
            )),
        })
}

/// Re-sort the journal file at `journal_path` in place ([`sort::plan`] then
/// [`sort::apply`]) and return how many transactions moved; `0`, with
/// nothing written, when it is already in order. `journal_id` names the file
/// in errors. The caller re-opens the editor.
///
/// What Ledgeline's sort route does once confirmed, and what an import does on its own
/// when `autoSortJournal` is on.
pub fn sort_in_place(
    vault: &dyn Vault,
    journal_path: &VaultPath,
    journal_id: &str,
) -> Result<usize, ImportError> {
    let (text, pin) = read_text_pinned(vault, journal_path).map_err(journal_unreadable)?;
    let plan = sort::plan(&text).map_err(|error| ImportError::BadRequest(error.to_string()))?;
    if plan.unchanged {
        return Ok(0);
    }
    let sorted =
        sort::apply(&text, &plan).map_err(|error| ImportError::BadRequest(error.to_string()))?;
    // Pinned to the identity and bytes just planned from: never through a link
    // swapped in since, never over an edit saved since.
    vault
        .replace(journal_path, sorted.as_bytes(), &pin)
        .map_err(|error| match error {
            VaultError::Changed { .. } => ImportError::Conflict(format!(
                "{} changed on disk while it was being re-sorted, so nothing was changed. Reload \
                 and try again.",
                quoted(journal_id),
            )),
            other => ImportError::Internal(format!(
                "{} could not be re-sorted: {}. Nothing was changed.",
                quoted(journal_id),
                other.kind()
            )),
        })?;
    Ok(plan.moves.len())
}

/// One `ledgeline import` run, as the set of choices that define it.
///
/// The handles are the **relative** ones the request already carries — the same
/// strings `Plan::resolve` resolved — never absolute paths. That is the
/// no-path-disclosure rule applied to a new string on the
/// wire, and it is also what makes the rendered command runnable: the CLI
/// resolves its paths against the process's working directory, so the command
/// reproduces this run when it is run from the journal's own directory, which is
/// what the panel tells the user.
pub struct CliRun<'a> {
    /// The statement file, by the name it arrived under — see
    /// [`Stage::upload_name`]. It is the one thing here that names a file
    /// outside the journal's tree, and the only honest answer available: a
    /// dropped upload has a name, not a location.
    pub input: &'a str,
    /// Which statement of a multi-statement `input` (zero-based), or `None`
    /// when it holds one — see [`Stage::statement`]. Rendered 1-based, as
    /// `--statement` takes it.
    pub statement: Option<usize>,
    /// The four handles plus the balance, exactly as resolved.
    pub plan: &'a WireDryRunRequest,
    /// The root journal's handle, and `None` when it IS the file being written
    /// to. Omitted in that case because `--root-journal 2026.journal -j
    /// 2026.journal` is noise, and because the flag's default is precisely that.
    pub root_journal: Option<&'a str>,
    pub write_assertion: bool,
    pub sort: bool,
    pub dry_run: bool,
    /// How many review overrides the screen's import carries.
    /// They have no command-line spelling, so a non-zero count is reported
    /// beside the command rather than in it — see [`cli_note`].
    pub reviewed_edits: usize,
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
pub fn cli_argv(run: &CliRun<'_>) -> Vec<String> {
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
pub fn cli_invocation(run: &CliRun<'_>) -> String {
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
pub fn shell_quote(argument: &str) -> String {
    /// Characters a shell leaves entirely alone, and which therefore need no
    /// quoting. Conservative on purpose — anything not on this list is quoted,
    /// so a character nobody thought about is safe by default rather than
    /// dangerous by default.
    pub fn is_bare(c: char) -> bool {
        c.is_ascii_alphanumeric() || "._-/:=+,@".contains(c)
    }
    if !argument.is_empty() && argument.chars().all(is_bare) {
        return argument.to_string();
    }
    format!("'{}'", argument.replace('\'', r"'\''"))
}

/// Bank sync imports through exactly this pipeline — stage, [`run_dry_run`],
/// [`run_commit`] — as `ledgeline import` does, with the very request types
/// the routes deserialize, so a synced row lands exactly as the same CSV
/// imported by hand would. Nothing here re-implements the import. The handles
/// ([`HeadlessImport`]) and the answer ([`HeadlessPreview`]) are
/// `ledgeline-sync`'s, which asks for this through `SyncHost`.
pub fn headless_request(import: &HeadlessImport) -> WireDryRunRequest {
    WireDryRunRequest {
        stage_id: import.stage_id.clone(),
        rules_id: import.rules_id.clone(),
        csv_path: import.csv_name.clone(),
        journal_id: import.journal_id.clone(),
        balance: None,
        balance_account: None,
        overrides: Vec::new(),
        private_dir: Some(import.csv_dir.clone()),
    }
}

/// Write `import`'s seed (if any) beside its CSV, where the stage's run
/// copies and hledger's catch-up read it.
pub fn plant_seed(import: &HeadlessImport) -> Result<(), ImportError> {
    import.seed.as_ref().map_or(Ok(()), |seed| {
        seed.write_beside(&import.csv_dir, &import.csv_name)
            .map_err(|error| {
                ImportError::Internal(format!(
                    "the sync's import state could not be written: {}",
                    error.kind()
                ))
            })
    })
}

/// Stage `csv` (already a header-plus-rows CSV the host wrote) under the
/// display name `name`. Unlike an upload there is nothing to detect or
/// convert, and no candidate rules files to rank: the source's rules file is
/// already chosen. Answers the stage id.
///
/// # Errors
/// The stage could not be written.
pub fn stage_csv(state: &dyn ImportHost, name: &str, csv: &str) -> Result<String, ImportError> {
    state
        .stages()
        .put_headless(csv, name)
        .map(|(id, _)| id.as_str().to_string())
        .map_err(|error| {
            ImportError::Internal(format!("could not stage the sync CSV: {}", error.kind()))
        })
}

/// Stage a statement file the user saved (a watched source's file) as the
/// import screen's drop zone stages an upload: detected and converted, its
/// first statement chosen. Answers the stage id.
///
/// A whole-book export (QuickBooks, QIF, a posting-row CSV preset) is refused:
/// it imports through Ledgeline's own mapping screen, never through a rules
/// file. So is a spreadsheet on a host without a [`super::SpreadsheetReader`].
///
/// # Errors
/// The file isn't a statement this host can read.
pub fn stage_upload(
    state: &dyn ImportHost,
    name: &str,
    bytes: &[u8],
) -> Result<String, ImportError> {
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err(ImportError::BadRequest(format!(
            "this file is larger than the {} MiB import limit",
            MAX_UPLOAD_BYTES / (1024 * 1024)
        )));
    }
    if let Some(parsed) = detect_book(state, name, bytes) {
        let parsed = parsed?;
        return Err(ImportError::BadRequest(format!(
            "this is a {} (a whole set of books, not a statement); import it in Ledgeline",
            export_noun(parsed.source)
        )));
    }
    stage_statement(state, name, bytes, 0).map(|staged| staged.id.as_str().to_string())
}

/// One converted, staged statement: what [`stage_statement`] answers.
pub struct StagedStatement {
    pub id: StageId,
    pub stage: Arc<Stage>,
    pub tabular: Arc<Tabular>,
}

/// Detect, convert and stage the statement in `bytes`, its `statement`-th
/// statement chosen (zero-based; a multi-statement OFX). A spreadsheet goes
/// through the host's [`super::SpreadsheetReader`], and is refused with
/// [`SPREADSHEETS_UNSUPPORTED`] when there is none.
///
/// # Errors
/// The file isn't a statement this host can read, or could not be staged.
pub fn stage_statement(
    state: &dyn ImportHost,
    name: &str,
    bytes: &[u8],
    statement: usize,
) -> Result<StagedStatement, ImportError> {
    let format = convert::detect(name, bytes).map_err(convert_error)?;
    let tabular = if format.is_spreadsheet() {
        state
            .spreadsheets()
            .ok_or_else(|| ImportError::BadRequest(SPREADSHEETS_UNSUPPORTED.to_string()))?
            .convert(format, bytes, statement)
    } else {
        convert::convert_statement(format, bytes, statement)
    }
    .map_err(convert_error)?;
    let tabular = Arc::new(tabular);
    let csv = convert::to_csv(&tabular);
    let chosen = (!tabular.statements.is_empty()).then_some(tabular.statement_index);
    let (id, stage) = state
        .stages()
        .put(&csv, format, name, chosen)
        .map_err(|error| {
            ImportError::Internal(format!("could not stage this upload: {}", error.kind()))
        })?;
    if let Some(rows) = audit_rows::count_rows(format, bytes, statement) {
        stage.count_rows(rows);
    }
    Ok(StagedStatement { id, stage, tabular })
}

/// A conversion failure: every variant describes the file the caller sent.
pub fn convert_error(error: ConvertError) -> ImportError {
    ImportError::BadRequest(error.to_string())
}

/// Is this file a whole-book export (a QuickBooks Journal report, a QIF file,
/// a posting-row CSV preset), and if so its parse
/// ([`book_import::detect_and_parse_with`]). The QuickBooks workbook reader is
/// the host's [`super::SpreadsheetReader`]; without one only a non-workbook
/// QuickBooks export is recognised, so a workbook is never opened in process.
///
/// `Some(Err(..))` is a file unmistakably in one of those formats that could
/// not be read.
pub fn detect_book(
    state: &dyn ImportHost,
    name: &str,
    bytes: &[u8],
) -> Option<Result<QbJournal, ImportError>> {
    book_import::detect_and_parse_with(name, bytes, |bytes| match state.spreadsheets() {
        Some(reader) => reader.quickbooks(bytes),
        None if convert::might_be_workbook(bytes) => None,
        None => qb_journal::detect(bytes).then(|| qb_journal::parse(bytes)),
    })
    .map(|parsed| parsed.map_err(|error| ImportError::BadRequest(error.to_string())))
}

/// How a message names an export from `source`: `QuickBooks Journal export`,
/// `QIF export`.
#[must_use]
pub fn export_noun(source: ImportSource) -> String {
    match source {
        ImportSource::QuickBooks => "QuickBooks Journal export".to_string(),
        other => format!("{} export", other.label()),
    }
}

/// [`run_dry_run`] for a headless import.
pub fn headless_dry_run(
    state: &dyn ImportHost,
    import: &HeadlessImport,
) -> Result<HeadlessPreview, ImportError> {
    plant_seed(import)?;
    Ok(match run_dry_run(state, &headless_request(import))? {
        WireDryRun::Proposed(proposal) => HeadlessPreview::Proposed {
            count: proposal.count,
            entries: proposal.entries,
        },
        WireDryRun::Failed(failed) => HeadlessPreview::Failed {
            stderr: failed.failed.stderr,
        },
    })
}

/// [`run_commit`] for a headless import: how many transactions it appended,
/// and hledger's import state beside the CSV afterwards. The caller holds
/// the host's import write lock.
pub fn headless_commit(
    state: &dyn ImportHost,
    import: &HeadlessImport,
) -> Result<HeadlessCommit, ImportError> {
    plant_seed(import)?;
    let added = run_commit(
        state,
        &WireCommitRequest {
            plan: headless_request(import),
            write_assertion: false,
            journal_edits: Vec::new(),
            fill_details: false,
        },
    )?
    .imported;
    let dedup = DedupState::read_beside(&import.csv_dir, &import.csv_name).map_err(|error| {
        ImportError::Internal(format!(
            "{added} transactions were imported, but the record of them could not be \
             read back ({}); the next sync may propose them again",
            error.kind()
        ))
    })?;
    Ok(HeadlessCommit { added, dedup })
}

/// The rows of `import`'s staged CSV that dedup by date, with the `.latest`
/// text `latest`, counts as imported already, as `.seen` lines: what rules
/// that changed to dedup by id start from. `None` when the native engine
/// can't read the statement with these rules.
#[must_use]
pub fn headless_imported_by_date(
    state: &dyn ImportHost,
    import: &HeadlessImport,
    latest: &str,
) -> Option<String> {
    let plan = Plan::resolve(state, &headless_request(import)).ok()?;
    let bytes = plan.staged.aligned_bytes(plan.skip).ok()?;
    // Whichever engine imports it: the state is the same for both.
    let conversion = engine::convert(
        &NativeInput {
            data: Path::new(&plan.csv_name),
            bytes: &bytes,
            rules: &plan.rules,
            converted: true,
        },
        &mut engine::read_from_disk,
    )
    .ok()?;
    let before = dedup::State {
        latest: Some(latest.to_string()),
        seen: None,
    };
    let read: Vec<(&str, &str)> = conversion
        .origins
        .iter()
        .zip(dedup::fresh(&conversion, &before))
        .filter(|(_, fresh)| !fresh)
        .map(|(origin, _)| {
            (
                origin.date.as_str(),
                origin.key.as_deref().unwrap_or_default(),
            )
        })
        .collect();
    Some(dedup::seen_text(None, &read).unwrap_or_default())
}

/// How many columns of a preview row are carried, and how many characters of
/// each cell. Together these bound one preview at a few kilobytes regardless of
/// what the upload contained.
pub const PREVIEW_COLUMNS: usize = 64;

/// See [`PREVIEW_COLUMNS`].
pub const PREVIEW_CELL_CHARS: usize = 200;

/// One preview row, clipped in width and per cell.
pub fn clip_row(row: &[String]) -> Vec<String> {
    row.iter()
        .take(PREVIEW_COLUMNS)
        .map(|cell| cell.chars().take(PREVIEW_CELL_CHARS).collect())
        .collect()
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
pub fn print_json(
    hledger: &Hledger,
    data: &Path,
    rules: &Path,
    aliases: &[String],
) -> Option<Value> {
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
pub fn print_invocation(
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

#[cfg(test)]
mod staging_tests {
    //! Headless staging against a host with no spreadsheet reader: CSV still
    //! stages, a spreadsheet and a whole-book export are refused by name.

    use super::*;
    use crate::JournalEditor;
    use crate::hledger_conf::UserConfDirs;
    use crate::import::host::{Books, ImportHost};
    use crate::import::stage::StageArea;

    /// The least host staging needs: a staging area, no books, no editor.
    struct Bare {
        stages: StageArea,
        conf: UserConfDirs,
    }

    impl Bare {
        fn new() -> Self {
            Self {
                stages: StageArea::new(std::env::temp_dir()),
                conf: UserConfDirs::default(),
            }
        }
    }

    impl ImportHost for Bare {
        fn books(&self) -> Books {
            unreachable!("staging never reads the books")
        }
        fn stages(&self) -> &StageArea {
            &self.stages
        }
        fn hledger(&self) -> Result<Hledger, ImportError> {
            Err(ImportError::Unavailable("no hledger here".into()))
        }
        fn hledger_conf_dirs(&self) -> &UserConfDirs {
            &self.conf
        }
        fn temp_dir(&self) -> PathBuf {
            std::env::temp_dir()
        }
        fn auto_sort_journal(&self) -> bool {
            false
        }
        fn lock_editor(&self) -> Result<EditorGuard<'_>, ImportError> {
            Err(crate::import::editing_disabled())
        }
        fn save_and_publish(&self, _: &mut Option<JournalEditor>) -> Result<(), ImportError> {
            Err(crate::import::editing_disabled())
        }
        fn resync_from_disk(&self, _: &mut Option<JournalEditor>) -> Result<(), ImportError> {
            Ok(())
        }
        fn reopen_editor(&self) -> Option<Result<(), crate::EditError>> {
            None
        }
    }

    #[test]
    fn a_csv_stages_without_a_spreadsheet_reader() {
        let host = Bare::new();
        let id = stage_upload(&host, "bank.csv", b"Date,Amount\n2026-01-05,-54.20\n")
            .expect("a CSV stages");
        let id = StageId::parse(&id).expect("a stage id");
        assert!(host.stages().get(&id).is_some());
    }

    #[test]
    fn a_spreadsheet_is_refused_without_a_reader() {
        let host = Bare::new();
        // An xlsx is a zip: its end-of-central-directory record is enough for
        // detection, and nothing may open it in process.
        let error = stage_upload(&host, "bank.xlsx", b"PK\x03\x04junkPK\x05\x06tail")
            .expect_err("no reader, no spreadsheet");
        assert_eq!(
            error,
            ImportError::BadRequest(SPREADSHEETS_UNSUPPORTED.to_string())
        );
    }

    #[test]
    fn a_whole_book_export_is_refused_by_name() {
        let host = Bare::new();
        let qif = b"!Type:Bank\nD01/05/2026\nT-54.20\nPCoffee\n^\n";
        let error = stage_upload(&host, "books.qif", qif).expect_err("not a statement");
        assert!(
            matches!(&error, ImportError::BadRequest(message) if message.contains("QIF export")),
            "{error:?}"
        );
    }

    #[test]
    fn a_staged_csv_is_kept_under_its_name() {
        let host = Bare::new();
        let id = stage_csv(&host, "inbox.csv", "Date,Amount\n2026-01-05,-54.20\n").expect("staged");
        let staged = host
            .stages()
            .get(&StageId::parse(&id).expect("a stage id"))
            .expect("held");
        assert_eq!(staged.upload_name(), "inbox.csv");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_account_must_be_in_the_books() {
        let known = [
            "assets:bank:checking",
            "assets:bank:checking:joint",
            "assets:broker:{2026-01-02, $5}",
            "liabilities:Visa",
        ];
        let said = |typed: &str| match require_account(known, typed) {
            Ok(()) => None,
            Err(ImportError::BadRequest(message)) => Some(message),
            Err(_) => panic!("{typed}: another error"),
        };
        // The second is posted to only through its lots.
        for there in ["assets:bank:checking", "assets:broker", "liabilities:Visa"] {
            assert_eq!(said(there), None, "{there}");
        }
        for (typed, hint) in [
            // The one that ends with it, before the two that contain it.
            ("checking", Some("assets:bank:checking")),
            ("visa", Some("liabilities:Visa")),
            ("assets:bank", None),
            ("assets:chequing", None),
        ] {
            let message = said(typed).expect("refused");
            assert!(message.contains(typed), "{message}");
            assert_eq!(
                message.split_once("did you mean ").map(|(_, name)| name),
                hint.map(|name| format!("{name}?")).as_deref(),
                "{message}"
            );
        }
    }
}
