//! Sync **sources**: the `[[sync.source]]` entries that are not bank feeds —
//! a `ledgeline-fetcher` recipe, CSV files the user saves into the books
//! folder, or Apple receipt emails saved as `.eml` — run by **Sync now** and
//! auto sync after the bank links, and imported through the same headless
//! stage → dry run → commit as everything else
//! ([`super::engine::import_staged`]).
//!
//! # Dedup is hledger's, under one stable name per source
//!
//! hledger keeps its import state (`.latest.NAME` by date, `.seen.NAME` for
//! `dedup uid`) beside the DATA file, keyed by its name. So whatever a source
//! reads — a fetch, any number of differently named CSVs, a folder of emails —
//! is imported as `<id>.csv` in a private folder of the run's own in the
//! cache ([`super::import::ImportDir`]), never in the books: one name and one
//! dedup state per source. The state is handed in as a seed ([`DedupState`])
//! written beside the CSV before the first dry run, and taken back from the
//! last commit. Overlapping files import their overlap once; an unchanged
//! file re-runs to zero new rows. The user's files are never moved or
//! changed, and nothing but the journal is written into the books.
//!
//! Between runs the state is shared through the books' device files: the
//! seed is every device's merged `seen` or `latest`, whichever is kept up to
//! date ([`super::shared::dedup_seed`]), and what a commit leaves goes into this
//! device's file ([`super::shared::DeviceStore::record_commit`]). A host
//! without device files keeps it in [`SourceState::dedup`] instead.
//!
//! # Trust
//!
//! `ledgeline.toml` is untrusted. Its paths were checked as text by
//! `feeds::config`; here each is resolved inside the journal's folder through
//! the vault (symlinks included) before it is read or run, and a watch only
//! ever yields files inside it ([`ledgeline_core::feeds::watch`]). A fetcher's
//! login lives in this computer's keychain (`ledgeline-fetcher auth add`),
//! never in the books; a recipe without one on this computer is
//! **not on this device** — the normal state of books shared between people —
//! and auto sync skips it without a word.
//!
//! A fetcher also needs this computer's **approval** before it runs: a
//! recipe in shared books names hosts someone else chose. The approval
//! (`syncApproved` in the global `ui-prefs.toml`, never in the books) binds
//! the source to a fingerprint of the recipe and every file it pulls in, so
//! a recipe that changes — a `git pull`, another person's edit — asks again.
//! A source added or re-pointed through this computer's own UI is approved
//! as it is saved. Watched files contact nobody and need no approval.
//!
//! # When auto sync runs one
//!
//! A fetcher at most once per `autoSyncEveryHours`, and at most
//! [`auto::AUTO_MAX`] times a UTC day (**Sync now** refuses past
//! [`auto::MANUAL_MAX`]); a watched source only when the files it matches have
//! changed since its last run. **Sync now** runs every enabled source.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

use ledgeline_core::edit::Fingerprint;
use ledgeline_core::feeds::config::{SourceKind, SourceLink, SyncConfig};
use ledgeline_core::feeds::watch::{self, WatchError};
use ledgeline_core::import::engine as import_engine;
use ledgeline_core::rules::RulesPath;
use ledgeline_core::rules::exec::program::{self, DedupMode};
use ledgeline_core::rules::id_line::{self, IdLine};
use ledgeline_core::vault::{Entry, VaultPath};
use serde::{Deserialize, Serialize};

use ledgeline_core::feeds::devices::{self, Dedup, FileStamp, Merged, SyncDate, Unit};

use super::api::RunCtx;
use super::auto::{self, Mode};
use super::claims::{self, Acquired, UnitId};
use super::engine::{self, StagedFailure};
use super::fetched;
use super::import::{DedupState, HeadlessImport, MAX_UPLOAD_BYTES};
use super::shared::DeviceStore;
use super::wire::WireElsewhere;
use super::{SyncHost, SyncList, SyncSettings, link, read_state, update_state};
use crate::auth::Profiles;
use crate::config::{ProfileName, Since};
use crate::{Fetcher, Recipe, RunOptions};

/// The folder under `syncSourceDir` the sources' own folders go in, apart
/// from the bank connections' (whose names are slugs too).
pub const SOURCES_FOLDER: &str = "sources";

/// The most warnings one run keeps.
const MAX_WARNINGS: usize = 20;

// ===========================================================================
// Wire
// ===========================================================================

/// Why a source can't run, or what went wrong when it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceProblemCode {
    /// The fetcher's login was refused or has expired.
    NeedsLogin,
    /// The fetcher's login isn't in this computer's keychain. Normal for
    /// shared books: not an error, and auto sync skips it quietly.
    NotOnThisDevice,
    /// The fetcher was added (or its recipe changed) somewhere else, and
    /// this computer hasn't allowed it to run. Not an error either: auto sync
    /// skips it quietly until someone allows it.
    NeedsApproval,
    /// The recipe, rules file, journal file or watched path isn't there.
    MissingFile,
    /// A path leads outside the journal's folder (or somewhere hidden).
    OutsideFolder,
    Error,
}

/// A source's problem, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceProblem {
    pub code: SourceProblemCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub hint: Option<String>,
    /// `needsApproval`: the hosts the recipe would contact, as far as they
    /// can be known before it runs.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub hosts: Vec<String>,
    /// `needsApproval`: what an approval binds to. `POST …/approve` sends it
    /// back, so a recipe that changed after it was shown is not approved.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub fingerprint: Option<String>,
}

impl SourceProblem {
    fn new(code: SourceProblemCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            hosts: Vec::new(),
            fingerprint: None,
        }
    }

    fn error(message: impl Into<String>) -> Self {
        Self::new(SourceProblemCode::Error, message)
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Whether a run that ended with this failed (a toast-worthy outcome).
    /// "Not on this device" and "needs approval" are states, not failures.
    pub fn fails_run(&self) -> bool {
        !self.code.is_state()
    }
}

impl SourceProblemCode {
    /// A state of this computer rather than something that went wrong:
    /// auto sync skips the source quietly, and a stored one is stale as soon
    /// as the state changes.
    fn is_state(self) -> bool {
        matches!(self, Self::NotOnThisDevice | Self::NeedsApproval)
    }
}

/// What a source's last run did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastResult {
    /// Transactions appended.
    pub imported: usize,
    /// Files read (a fetch is one).
    pub files: usize,
    pub warnings: Vec<String>,
}

/// One `[[sync.source]]`, as the Accounts tab shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStatus {
    pub id: String,
    pub kind: &'static str,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch: Option<String>,
    pub rules: String,
    pub target: String,
    pub enabled: bool,
    /// ISO 8601, UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_result: Option<LastResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<SourceProblem>,
    /// This computer was told to stop mentioning it (`syncDismissed`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dismissed: bool,
    /// Another device is running it right now. Quiet: not a problem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syncing_elsewhere: Option<WireElsewhere>,
    /// A fetcher whose rules could go by id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_offer: Option<IdOffer>,
}

/// A fetcher's rules go by date, and have a `dedup uid` line commented out
/// that would make them go by id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdOffer {
    /// The line as it would be: `dedup uid %id`.
    pub line: String,
    /// The rules file the offer is about, as it was read.
    pub revision: String,
}

// ===========================================================================
// Memory (in sync-state.json)
// ===========================================================================

/// What a source remembers between runs, on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceState {
    #[serde(default)]
    pub last_run: Option<i64>,
    #[serde(default)]
    pub last_result: Option<LastResult>,
    #[serde(default)]
    pub problem: Option<SourceProblem>,
    /// A fetcher's runs by UTC day (today's only, after a run).
    #[serde(default)]
    pub runs: BTreeMap<String, u32>,
    /// A watched source's files (path, size, modified) when it last ran.
    #[serde(default)]
    pub fingerprint: Option<u64>,
    /// The last run didn't get through everything it read (a file that
    /// couldn't be imported, a journal that changed meanwhile): auto sync
    /// tries again once `autoSyncEveryHours` have passed, changed or not.
    #[serde(default)]
    pub retry: bool,
    /// hledger's import state for this source after its last import, for a
    /// host without device files (they keep it otherwise), or until this
    /// device's file could be written again; and read once to seed this
    /// device's file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup: Option<DedupState>,
}

/// The [`super::state::SyncState::sources`] key for `id` in the open ledger:
/// source ids are slugs, so two ledgers may well share one.
pub fn state_key<H: SyncHost>(state: &H, id: &str) -> Option<String> {
    let location = state.books().storage()?;
    Some(format!(
        "{}#{id}",
        location.key(location.main()).to_string_lossy()
    ))
}

fn remembered<H: SyncHost>(state: &H, memory: &super::state::SyncState, id: &str) -> SourceState {
    state_key(state, id)
        .and_then(|key| memory.sources.get(&key).cloned())
        .unwrap_or_default()
}

fn remember<H: SyncHost>(state: &H, id: &str, change: impl FnOnce(&mut SourceState)) {
    let Some(key) = state_key(state, id) else {
        return;
    };
    update_state(state, |memory| {
        change(memory.sources.entry(key).or_default())
    });
}

/// `epoch` as `2026-12-13T08:30:00Z`.
fn iso_time(epoch: i64) -> String {
    chrono::DateTime::from_timestamp(epoch, 0).map_or_else(
        || super::iso_utc(epoch),
        |time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    )
}

// ===========================================================================
// Status
// ===========================================================================

/// `syncDismissed`'s entry for a source or connection.
pub fn dismissed_key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

/// Every source's status: its definition, what this computer remembers, and
/// what the disk and keychain say now (a missing file, a login not on this
/// computer). Reads the keychain; runs nothing.
pub fn statuses<H: SyncHost>(
    state: &H,
    ctx: &link::Context,
    config: &SyncConfig,
    memory: &super::state::SyncState,
    dismissed: &[String],
    elsewhere: impl Fn(&str) -> Option<WireElsewhere>,
) -> Vec<SourceStatus> {
    let approved = approved_list(state);
    config
        .sources
        .iter()
        .map(|source| {
            let (live, id_offer) = match check(state, ctx, source, &approved) {
                Ok(ready) => (None, offer_ids(&ready)),
                Err(problem) => (Some(problem), None),
            };
            SourceStatus {
                syncing_elsewhere: elsewhere(&source.id),
                id_offer,
                ..status_of(
                    source,
                    &remembered(state, memory, &source.id),
                    live,
                    dismissed,
                )
            }
        })
        .collect()
}

fn status_of(
    source: &SourceLink,
    remembered: &SourceState,
    live: Option<SourceProblem>,
    dismissed: &[String],
) -> SourceStatus {
    SourceStatus {
        id: source.id.clone(),
        kind: source.kind.as_str(),
        label: source.label.clone(),
        recipe: source.recipe.clone(),
        watch: source.watch.clone(),
        rules: source.rules.clone(),
        target: source.target.clone(),
        enabled: source.enabled,
        last_run: remembered.last_run.map(iso_time),
        last_result: remembered.last_result.clone(),
        // What is wrong now beats what was wrong last time; a stored
        // "not on this device" or "needs approval" is stale once the login
        // is here and the fetcher allowed.
        problem: live.or_else(|| remembered.problem.clone().filter(|p| !p.code.is_state())),
        dismissed: dismissed.contains(&dismissed_key("source", &source.id)),
        syncing_elsewhere: None,
        id_offer: None,
    }
}

fn offer_ids(ready: &Ready) -> Option<IdOffer> {
    if ready.source.kind != SourceKind::Fetcher {
        return None;
    }
    let text = ready.rules.read_text()?;
    let found = commented_out_ids(&ready.rules, &text)?;
    Some(IdOffer {
        line: found.directive,
        revision: Fingerprint::of_bytes(text.as_bytes()).token(),
    })
}

/// The `dedup uid` line commented out in `text`, read from `rules`.
pub fn commented_out_ids(rules: &RulesPath, text: &str) -> Option<IdLine> {
    let path = rules.local_path()?;
    id_line::commented_out(&path, text, &mut import_engine::read_from_disk)
}

// ===========================================================================
// Checking a source's paths
// ===========================================================================

/// A source whose paths all resolved, with what its run reads.
struct Ready {
    source: SourceLink,
    rules: RulesPath,
    input: Input,
}

/// How a rules file tells a row it has imported from a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DedupBy {
    /// The newest date imported (the default).
    Date,
    /// `dedup uid`: each row's id.
    Uid,
    /// `dedup record`: each row's whole text.
    Record,
    /// `dedup none`: not at all.
    Never,
}

/// How `rules`, and the files it includes, dedup. By date when they can't be
/// read: the import says what is wrong with them.
fn dedup_by(rules: &RulesPath) -> DedupBy {
    let loaded = rules
        .local_path()
        .and_then(|path| program::load(&path, &mut import_engine::read_from_disk).ok());
    match loaded.and_then(|program| program.settings.dedup) {
        Some((DedupMode::Uid(_), _)) => DedupBy::Uid,
        Some((DedupMode::Record, _)) => DedupBy::Record,
        Some((DedupMode::None, _)) => DedupBy::Never,
        Some((DedupMode::Date, _)) | None => DedupBy::Date,
    }
}

/// Why source `id` can't run: the newest date imported is still to come, and
/// its rules need that date to know which rows are new. Going on without it
/// would import every row again, and going on with it would skip new rows
/// without a word.
fn imported_ahead(merged: &Merged, id: &str, by: DedupBy, now: i64) -> Option<SourceProblem> {
    let source = merged.sources.get(id)?;
    let newest_seen = devices::newest_seen(&source.dedup.seen).map(|newest| newest.date);
    let ahead = match by {
        // By date, the ids' own dates count too, after a change from
        // `dedup uid`.
        DedupBy::Date => source
            .latest_too_new
            .max(newest_seen.filter(|date| *date > devices::latest_date_allowed(now))),
        // The ids say which rows are new, unless they stopped being kept
        // before then (see `dedup_seed`).
        DedupBy::Uid | DedupBy::Record => source
            .latest_too_new
            .filter(|date| Some(*date) > newest_seen),
        DedupBy::Never => None,
    };
    let date = ahead?.iso();
    Some(
        SourceProblem::error(format!(
            "The last import from this source reached {date}, a date in the future, so its new \
             rows can't be told from the ones already imported."
        ))
        .hint(format!(
            "Nothing was imported. Syncing this source resumes by {date}. Rows dated before \
             then that arrive in the meantime are skipped even after it resumes, so add those \
             by hand."
        )),
    )
}

enum Input {
    /// The recipe's real path, and the login it names (if any).
    Recipe { path: PathBuf, recipe: Box<Recipe> },
    /// The watched files, oldest first.
    Files(Vec<Entry>),
}

fn missing(what: &str, path: &str) -> SourceProblem {
    SourceProblem::new(
        SourceProblemCode::MissingFile,
        format!("The {what} {path:?} isn't in the journal's folder."),
    )
}

fn outside(what: &str, path: &str) -> SourceProblem {
    SourceProblem::new(
        SourceProblemCode::OutsideFolder,
        format!(
            "The {what} {path:?} leads outside the journal's folder (or into a hidden one), so \
             Ledgeline won't read it."
        ),
    )
}

/// Resolve everything a run of `source` needs, with no network and no
/// import: the rules file, the target, and the recipe (with its login on
/// this computer) or the watched files.
fn check<H: SyncHost>(
    state: &H,
    ctx: &link::Context,
    source: &SourceLink,
    approved: &[String],
) -> Result<Ready, SourceProblem> {
    let location = ctx
        .location
        .as_ref()
        .ok_or_else(|| SourceProblem::error("No journal file is open."))?;
    let discovery = ctx
        .discovery
        .as_ref()
        .ok_or_else(|| SourceProblem::error("No journal file is open."))?;
    let rules = super::import::resolve_rules(discovery, &source.rules)
        .map_err(|_| missing("rules file", &source.rules))?;
    if !ctx
        .targets
        .iter()
        .any(|target| target.id == source.target && target.writable)
    {
        return Err(SourceProblem::new(
            SourceProblemCode::MissingFile,
            format!(
                "{:?} isn't a journal file Ledgeline can add to in these books.",
                source.target
            ),
        ));
    }
    let input = match source.kind {
        SourceKind::Fetcher => {
            let Loaded {
                path,
                recipe,
                fingerprint,
            } = load_recipe(location, source)?;
            if let Some(profile) = &recipe.auth {
                check_login(state, profile)?;
            }
            // After the login: a fetcher that can't run here anyway is "not
            // on this device", not a question about hosts.
            if !approved.contains(&approval_key(&source.id, &fingerprint)) {
                return Err(needs_approval(&recipe, fingerprint));
            }
            Input::Recipe { path, recipe }
        }
        SourceKind::Csv | SourceKind::AppleEmail => {
            let pattern = source.watch.as_deref().unwrap_or_default();
            let extension = if source.kind == SourceKind::Csv {
                "csv"
            } else {
                "eml"
            };
            let mut watched = watch::expand(
                &**location.vault(),
                &location.root_dir(),
                pattern,
                extension,
            )
            .map_err(|error| match error {
                WatchError::Missing => missing("watched path", pattern),
                WatchError::Outside => outside("watched path", pattern),
            })?;
            // Never what sync itself wrote: the keep folder.
            let settings = state.sync_settings();
            let skips = fetched::watch_skips(location, &[settings.keep_dir().unwrap_or_default()]);
            watched
                .files
                .retain(|file| !fetched::skipped(&file.path, &skips));
            // Oldest first, so date-based dedup sees statements in the order
            // they were saved.
            watched
                .files
                .sort_by(|a, b| (a.modified, a.path.as_str()).cmp(&(b.modified, b.path.as_str())));
            Input::Files(watched.files)
        }
    };
    Ok(Ready {
        source: source.clone(),
        rules,
        input,
    })
}

/// A fetcher's recipe, read.
pub struct Loaded {
    /// Its real path on this computer's disk.
    pub path: PathBuf,
    pub recipe: Box<Recipe>,
    /// What an approval of it binds to (`recipe_fingerprint`).
    pub fingerprint: String,
}

/// Resolve `source`'s recipe inside the journal's folder, read it, and
/// fingerprint it. Touches neither the keychain nor the network.
pub fn load_recipe(
    location: &ledgeline_core::location::JournalLocation,
    source: &SourceLink,
) -> Result<Loaded, SourceProblem> {
    let vault = location.vault();
    let root = location.root_dir();
    let recipe = source.recipe.as_deref().unwrap_or_default();
    let path = root.join(recipe).map_err(|_| outside("recipe", recipe))?;
    let real = match vault.canonicalize(&path) {
        Ok(real) if real.starts_with(&root) && !hidden_below(&root, &real) => real,
        Ok(_) => return Err(outside("recipe", recipe)),
        Err(ledgeline_core::vault::VaultError::NotFound { .. }) => {
            return Err(missing("recipe", recipe));
        }
        Err(_) => return Err(outside("recipe", recipe)),
    };
    if !vault.is_file(&real) {
        return Err(missing("recipe", recipe));
    }
    let local = vault.local_path(&real).ok_or_else(|| {
        SourceProblem::error("Fetchers only run where the books are on this computer's disk.")
    })?;
    let unreadable = |error: &dyn std::fmt::Display| {
        SourceProblem::error(format!("The recipe {recipe:?} can't be read: {error}"))
    };
    // Fingerprinted first: what then runs was read no earlier than this.
    let fingerprint = recipe_fingerprint(source, &local).map_err(|error| unreadable(&error))?;
    let parsed = Recipe::from_file(&local, &[]).map_err(|error| unreadable(&error))?;
    Ok(Loaded {
        path: local,
        recipe: Box::new(parsed),
        fingerprint,
    })
}

/// The hex digits of a fingerprint kept: 64 bits, plenty to tell one
/// version of a recipe from another.
const FINGERPRINT_HEX: usize = 16;

/// What an approval binds to: SHA-256 of the source's kind and recipe path,
/// every line of the recipe with its `@file` includes expanded as the
/// fetcher expands them, the `--body` files those lines read, and a local
/// `--spec` (whose servers an operation calls). Any of them changing asks
/// for approval again.
fn recipe_fingerprint(
    source: &SourceLink,
    local: &std::path::Path,
) -> Result<String, crate::Error> {
    use sha2::{Digest, Sha256};
    let dir = local.parent().unwrap_or(std::path::Path::new(""));
    let expanded = crate::args::expand(&[format!("@{}", local.display())], dir)?;
    let mut hasher = Sha256::new();
    let mut part = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    part(source.kind.as_str().as_bytes());
    part(source.recipe.as_deref().unwrap_or_default().as_bytes());
    for arg in &expanded.args {
        part(arg.value.as_bytes());
        // A file an argument names, read as the recipe parser reads it
        // (relative to the args file that wrote it).
        let named = flag_value(&arg.value, "--body")
            .and_then(|body| body.strip_prefix('@'))
            .or_else(|| {
                flag_value(&arg.value, "--spec")
                    .filter(|v| !v.starts_with("https://") && !v.starts_with("http://"))
            });
        if let Some(file) = named {
            // A file that can't be read fails the recipe itself (or, for a
            // spec, its run); its absence is fingerprinted as absence.
            part(&std::fs::read(arg.dir.join(file.trim())).unwrap_or_default());
        }
    }
    let digest = hasher.finalize();
    Ok(digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
        .chars()
        .take(FINGERPRINT_HEX)
        .collect())
}

/// The value of `--flag=value` or `--flag value` in one recipe line.
fn flag_value<'a>(line: &'a str, flag: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(flag)?;
    rest.strip_prefix('=')
        .or_else(|| rest.strip_prefix(' '))
        .map(str::trim)
}

/// `syncApproved`'s entry for source `id` at `fingerprint`.
pub fn approval_key(id: &str, fingerprint: &str) -> String {
    format!("{id}:{fingerprint}")
}

/// "Allow it on this computer first", naming where it would go.
fn needs_approval(recipe: &Recipe, fingerprint: String) -> SourceProblem {
    let known = recipe.known_hosts();
    let mut places: Vec<String> = known.hosts.clone();
    if known.more {
        places.push(if known.hosts.is_empty() {
            "hosts it works out as it runs".to_string()
        } else {
            "others it works out as it runs".to_string()
        });
    }
    let places = match places.as_slice() {
        [] => "no host it names".to_string(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    SourceProblem {
        hosts: known.hosts,
        fingerprint: Some(fingerprint),
        ..SourceProblem::new(
            SourceProblemCode::NeedsApproval,
            format!(
                "This fetcher was added or changed somewhere else and isn't allowed on this \
                 computer yet. It contacts {places}."
            ),
        )
        .hint("Allow it on this computer to let Sync now and auto sync run it.")
    }
}

/// Whether `path` has a hidden part below `root`.
fn hidden_below(root: &VaultPath, path: &VaultPath) -> bool {
    path.segments()
        .skip(root.segments().count())
        .any(|segment| segment.starts_with('.'))
}

/// The keychain profiles this server reads fetcher logins from.
fn profiles<H: SyncHost>(state: &H) -> Profiles {
    // Never the LEDGELINE_FETCHER_TOKEN_* environment: inside the app a
    // login is the keychain's, so what runs is what the user set up.
    Profiles::new(state.session().fetcher_store()).with_env(|_| None)
}

/// The command that stores a login on this computer.
fn add_hint(profile: &str) -> String {
    format!(
        "On this computer, run `ledgeline-fetcher auth add {profile} --kind … --host …` (see \
         \"Fetchers\" in the docs), then sync again."
    )
}

/// Whether `profile` is in this computer's keychain: absent is
/// "not on this device", a store that can't be read is an error.
fn check_login<H: SyncHost>(state: &H, profile: &ProfileName) -> Result<(), SourceProblem> {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return Ok(());
    };
    let profiles = profiles(state);
    // Every caller is on the blocking pool (status and runs both go through
    // `sync::blocking`), where waiting on the runtime is allowed.
    let found = handle.block_on(profiles.get(profile));
    match found {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(SourceProblem::new(
            SourceProblemCode::NotOnThisDevice,
            format!(
                "The login {:?} this fetcher uses isn't set up on this computer.",
                profile.0
            ),
        )
        .hint(add_hint(&profile.0))),
        Err(error) => Err(SourceProblem::error(format!(
            "The keychain couldn't be read for the login {:?}: {error}",
            profile.0
        ))),
    }
}

/// A fingerprint of the files a watch matched: which, how big, how new.
fn fingerprint(files: &[Entry]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for file in files {
        file.path.as_str().hash(&mut hasher);
        file.size.hash(&mut hasher);
        file.modified.hash(&mut hasher);
    }
    hasher.finish()
}

// ===========================================================================
// Running
// ===========================================================================

/// Run the sources `only` names (every source when `None`; a disabled one
/// only when named), in `mode`. The caller holds the sync run lock. Never
/// fails: every outcome is in the answer and in `sync-state.json`.
pub async fn run<H: SyncHost>(
    state: &H,
    ctx: &RunCtx,
    mode: Mode,
    config: &SyncConfig,
    settings: &SyncSettings,
    only: Option<&str>,
) -> Vec<SourceStatus> {
    let mut out = Vec::new();
    for source in &config.sources {
        let wanted = match only {
            Some(id) => source.id == id,
            None => source.enabled,
        };
        if wanted && let Some(status) = run_one(state, ctx, mode, source, settings).await {
            out.push(status);
        }
    }
    out
}

/// What one source's run produced, before it is recorded.
struct Outcome {
    result: LastResult,
    problem: Option<SourceProblem>,
    /// Something it read wasn't dealt with, though nothing stopped the run:
    /// not recorded as done, so it is tried again.
    incomplete: bool,
}

impl Outcome {
    /// Nothing done, because of `problem`.
    fn stopped(problem: SourceProblem) -> Self {
        Self {
            result: LastResult::default(),
            problem: Some(problem),
            incomplete: false,
        }
    }
}

/// Run one source. `None` when auto sync had nothing to do for it (not due,
/// unchanged, not on this device): nothing is recorded then. A source another
/// device is running is skipped with its `syncingElsewhere` set, and nothing
/// recorded either.
async fn run_one<H: SyncHost>(
    state: &H,
    run: &RunCtx,
    mode: Mode,
    source: &SourceLink,
    settings: &SyncSettings,
) -> Option<SourceStatus> {
    let now = run.clock.now();
    let auto = mode == Mode::Auto;
    let worker = state.clone();
    let wanted = source.clone();
    let store = run.store.clone();
    let checked = state
        .blocking(move || {
            let snapshot = worker.books();
            let ctx = link::Context::of(&worker, &snapshot);
            let memory = read_state(&worker);
            let approved = approved_list(&worker);
            let ready = check(&worker, &ctx, &wanted, &approved)
                .map(|ready| {
                    let by = dedup_by(&ready.rules);
                    (ready, by)
                })
                .map_err(Box::new);
            Ok((
                ready,
                remembered(&worker, &memory, &wanted.id),
                store.map(|store| store.merged(now)),
            ))
        })
        .await;
    let (checked, before, shared) = match checked {
        Ok(checked) => checked,
        Err(error) => (
            Err(Box::new(SourceProblem::error(error.to_string()))),
            SourceState::default(),
            None,
        ),
    };

    let outcome = match checked {
        Err(problem) if problem.code.is_state() && auto => return None,
        // Already recorded: the five-minute tick has nothing new to say.
        Err(problem) if auto && before.problem.as_ref() == Some(&*problem) => return None,
        Err(problem) => Outcome::stopped(*problem),
        Ok(_) if !state.editing_enabled() => {
            if auto {
                return None;
            }
            Outcome::stopped(SourceProblem::error(
                "This ledger is open read-only, so nothing can be imported.",
            ))
        }
        Ok((ready, by)) => {
            let root = state
                .books()
                .storage()
                .map(|location| location.root_dir())
                .unwrap_or_default();
            if auto && !due(&ready, &before, shared.as_ref(), &root, now, settings) {
                return None;
            }
            // Before the claim, so auto sync doesn't write to the books'
            // folder on every tick while it waits for the date.
            let ahead = |merged: &Merged| imported_ahead(merged, &source.id, by, run.clock.now());
            if let Some(problem) = shared.as_ref().and_then(ahead) {
                if auto && before.problem.as_ref() == Some(&problem) {
                    return None;
                }
                return Some(record(state, source, now, Outcome::stopped(problem)));
            }
            let claim = match claims::acquire(
                run.store.clone(),
                UnitId::Source(source.id.clone()),
                run.app,
                run.clock,
                run.settle,
            )
            .await
            {
                Acquired::Claimed(claim) => claim,
                Acquired::Elsewhere(held) => {
                    let dismissed = dismissed_list(state);
                    return Some(SourceStatus {
                        syncing_elsewhere: Some(held.into()),
                        ..status_of(source, &before, None, &dismissed)
                    });
                }
                Acquired::Refused(why) => {
                    return Some(record(
                        state,
                        source,
                        now,
                        Outcome::stopped(SourceProblem::error(why)),
                    ));
                }
            };
            // The snapshot above is from before the claim, whose settle can
            // wait seconds for other devices' files: read them again, so the
            // due check, the seed and the fetch start see what another device
            // recorded meanwhile.
            let fresh = match run.store.clone() {
                Some(store) => {
                    let at = run.clock.now();
                    let worker = state.clone();
                    let id = source.id.clone();
                    let kept = before.dedup.clone();
                    state
                        .blocking(move || Ok(merged_with_kept(&worker, &store, &id, kept, at)))
                        .await
                        .ok()
                }
                None => None,
            };
            if auto
                && !due(
                    &ready,
                    &before,
                    fresh.as_ref(),
                    &root,
                    run.clock.now(),
                    settings,
                )
            {
                claim.release(run.clock).await;
                return None;
            }
            if let Some(problem) = fresh.as_ref().and_then(ahead) {
                claim.release(run.clock).await;
                return Some(record(state, source, now, Outcome::stopped(problem)));
            }
            // Where every device's runs reached, and their import state; this
            // device's own without device files.
            let progress = match (run.store.as_ref(), fresh.as_ref()) {
                (Some(store), Some(merged)) => Progress {
                    since: devices::fetch_start(merged, Unit::Source(&source.id)),
                    by,
                    seed: super::shared::dedup_seed(merged, &source.id),
                    store: Some(store),
                },
                _ => Progress {
                    since: None,
                    by,
                    seed: before.dedup.clone().unwrap_or_default(),
                    store: None,
                },
            };
            let stamps = file_stamps(&ready, &root);
            let is_fetch = matches!(ready.input, Input::Recipe { .. });
            let outcome = run_ready(state, now, mode, ready, &before, progress, settings).await;
            if outcome.problem.is_none() && !outcome.incomplete {
                // A fetch ran through the local today; a watch read the files.
                let through = is_fetch
                    .then(|| SyncDate::from_iso(&auto::local_day(now, super::local_offset(now))))
                    .flatten();
                let id = source.id.clone();
                claim
                    .finish(run.clock, move |file, at| {
                        file.record_run(
                            Unit::Source(&id),
                            at,
                            through,
                            Dedup {
                                files: stamps,
                                ..Dedup::default()
                            },
                        );
                    })
                    .await;
            } else {
                claim.release(run.clock).await;
            }
            outcome
        }
    };

    Some(record(state, source, now, outcome))
}

/// Every device file merged as of `now`, with the import state of source `id`
/// this computer kept because its device file couldn't be written then
/// (`kept`). Saved in the device file first, if it can be now, so the other
/// devices hear of it too.
fn merged_with_kept<H: SyncHost>(
    state: &H,
    store: &DeviceStore,
    id: &str,
    kept: Option<DedupState>,
    now: i64,
) -> Merged {
    let Some(kept) = kept else {
        return store.merged(now);
    };
    if store.record_commit(id, &kept, now).is_ok() {
        remember(state, id, |memory| memory.dedup = None);
        return store.merged(now);
    }
    store.merged_with(id, &kept, now)
}

/// Note `outcome` as `source`'s last run at `now` in `sync-state.json`, and
/// answer its status.
fn record<H: SyncHost>(state: &H, source: &SourceLink, now: i64, outcome: Outcome) -> SourceStatus {
    let today = auto::utc_day(now);
    let recorded = outcome.problem.clone();
    let result = outcome.result.clone();
    remember(state, &source.id, |memory| {
        memory.last_run = Some(now);
        memory.last_result = Some(result);
        memory.problem = recorded;
        memory.runs.retain(|day, _| *day == today);
    });
    let dismissed = dismissed_list(state);
    let memory = read_state(state);
    // This run's own problem, as it happened (a stored "not on this
    // device" or "needs approval" is otherwise read as stale).
    status_of(
        source,
        &remembered(state, &memory, &source.id),
        outcome.problem,
        &dismissed,
    )
}

/// Whether auto sync should run `ready` now. With device files (`shared`):
/// a fetcher only when no device has run it within `autoSyncEveryHours`,
/// and a watch only when its files differ from what the last device to run
/// it read, or when the last run here left some of them for later. Without
/// device files, this device's own memory decides.
fn due(
    ready: &Ready,
    before: &SourceState,
    shared: Option<&Merged>,
    root: &VaultPath,
    now: i64,
    settings: &SyncSettings,
) -> bool {
    let unit = Unit::Source(&ready.source.id);
    let every = i64::from(settings.every_hours.max(1)) * 3_600;
    let rested = before.last_run.is_none_or(|last| now - last >= every);
    match &ready.input {
        Input::Recipe { .. } => {
            let rested = match shared {
                Some(merged) => rested && devices::is_due(merged, unit, settings.every_hours, now),
                None => rested,
            };
            let runs = before.runs.get(&auto::utc_day(now)).copied().unwrap_or(0);
            rested && runs < auto::AUTO_MAX
        }
        Input::Files(files) => {
            let changed_here =
                before.fingerprint != Some(fingerprint(files)) || (before.retry && rested);
            match shared.and_then(|merged| merged.sources.get(&ready.source.id)) {
                // Some device read them: run only if they changed since.
                Some(merged) if merged.progress.last_success.is_some() => {
                    changed_here && merged.dedup.files != stamps_of(files, root)
                }
                _ => changed_here,
            }
        }
    }
}

/// What a watch read, as the device files record it: books-relative paths,
/// sizes and modification times, sorted. Empty for a fetcher.
fn file_stamps(ready: &Ready, root: &VaultPath) -> Vec<FileStamp> {
    match &ready.input {
        Input::Files(files) => stamps_of(files, root),
        Input::Recipe { .. } => Vec::new(),
    }
}

fn stamps_of(files: &[Entry], root: &VaultPath) -> Vec<FileStamp> {
    let mut stamps: Vec<FileStamp> = files
        .iter()
        .map(|file| FileStamp {
            path: file
                .path
                .segments()
                .skip(root.segments().count())
                .collect::<Vec<_>>()
                .join("/"),
            size: file.size,
            modified: file
                .modified
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|since| i64::try_from(since.as_secs()).ok())
                .unwrap_or(0),
        })
        .collect();
    stamps.sort();
    stamps
}

/// One CSV to import.
struct Csv {
    /// Its display name (a statement's own file name).
    name: String,
    bytes: Vec<u8>,
    /// Written by Ledgeline or the fetcher (header on line 1), rather than a
    /// user's statement that needs the upload's detection and conversion.
    ours: bool,
}

/// Where a source's runs reached, across devices.
struct Progress<'a> {
    /// The fetch start: how far any device has fetched it.
    since: Option<SyncDate>,
    /// How the rules dedup. By id, the fetch reaches back over the recipe's
    /// `--lookback` from `since`. Dedup by date takes the first rows on the
    /// newest imported date as the ones it has, so a late row fetched again
    /// beside them gets one of them imported twice.
    by: DedupBy,
    /// hledger's import state to seed the import with.
    seed: DedupState,
    /// Where the state a commit leaves goes; `None` keeps it in
    /// `sync-state.json`.
    store: Option<&'a Arc<DeviceStore>>,
}

/// Fetch or read, then import under the import lock.
async fn run_ready<H: SyncHost>(
    state: &H,
    now: i64,
    mode: Mode,
    ready: Ready,
    before: &SourceState,
    progress: Progress<'_>,
    settings: &SyncSettings,
) -> Outcome {
    let Progress {
        since,
        by,
        seed,
        store,
    } = progress;
    let mut warnings = Vec::new();
    let mut incomplete = false;
    let id = ready.source.id.clone();
    // This run's private folder: where its CSV is imported from, and where
    // hledger's state for it is seeded and read back. Removed on return.
    let dir = match engine::import_dir(state) {
        Ok(dir) => dir,
        Err(problem) => {
            return Outcome::stopped(SourceProblem::error(problem.message));
        }
    };
    // The CSVs to import, in order.
    let mut inputs: Vec<Csv> = Vec::new();
    // This source's earlier fetches, when its rules now go by id for the
    // first time.
    let mut earlier: Vec<PathBuf> = Vec::new();
    let files;
    match &ready.input {
        Input::Recipe { path, recipe } => {
            let today = auto::utc_day(now);
            let runs = before.runs.get(&today).copied().unwrap_or(0);
            if mode == Mode::Manual && runs >= auto::MANUAL_MAX {
                return Outcome::stopped(SourceProblem::error(format!(
                    "This fetcher has already run {runs} times today; try again tomorrow."
                )));
            }
            // Counted before the network, like a bank request.
            remember(state, &id, |memory| {
                *memory.runs.entry(today).or_insert(0) += 1;
            });
            // The seed beside the data file before the fetch, so a recipe's
            // `--since=latest` reads where this source's imports reached.
            let name = format!("{id}.csv");
            if let Err(error) = seed.write_beside(dir.path(), &name) {
                return Outcome::stopped(SourceProblem::error(format!(
                    "The sync's private staging folder couldn't be written ({}).",
                    error.kind()
                )));
            }
            let since = since
                .and_then(|date| chrono::NaiveDate::parse_from_str(&date.iso(), "%Y-%m-%d").ok())
                .map(|date| {
                    if by == DedupBy::Uid {
                        reach_back(date, recipe)
                    } else {
                        date
                    }
                });
            match fetch(state, path, recipe, dir.path().join(name), since).await {
                Ok((csv, notes)) => {
                    warnings.extend(notes);
                    files = 1;
                    let unit = format!("{SOURCES_FOLDER}/{id}");
                    if changes_to_ids(&seed, by) {
                        earlier = engine::kept_fetches(state, &unit);
                    }
                    engine::keep_fetched(state, settings, &unit, &csv, now);
                    inputs.push(Csv {
                        name: format!("{id}.csv"),
                        bytes: csv,
                        ours: true,
                    });
                }
                Err(problem) => {
                    return Outcome::stopped(problem);
                }
            }
        }
        Input::Files(entries) => {
            let worker = state.clone();
            let entries = entries.clone();
            let kind = ready.source.kind;
            let currency = ready.source.currency.clone();
            let reading = id.clone();
            let read = state
                .blocking(move || {
                    Ok(read_files(
                        &worker,
                        &entries,
                        kind,
                        currency.as_deref(),
                        &reading,
                    ))
                })
                .await;
            match read {
                Ok(Read {
                    csvs: read,
                    count,
                    warnings: notes,
                    unread,
                }) => {
                    // Receipts converted to a CSV are kept like a fetch;
                    // the user's own statements already are theirs.
                    let unit = format!("{SOURCES_FOLDER}/{id}");
                    for csv in read.iter().filter(|csv| csv.ours) {
                        engine::keep_fetched(state, settings, &unit, &csv.bytes, now);
                    }
                    inputs = read;
                    files = count;
                    incomplete = unread;
                    warnings.extend(notes);
                }
                Err(error) => {
                    return Outcome::stopped(SourceProblem::error(error.to_string()));
                }
            }
        }
    }

    let fingerprint = match &ready.input {
        Input::Files(entries) => Some(fingerprint(entries)),
        Input::Recipe { .. } => None,
    };
    let _imports = state.import_writes().lock().await;
    let worker = state.clone();
    let source = ready.source.clone();
    let csv_dir = dir.path().to_path_buf();
    let store = store.map(Arc::clone);
    let had_kept = before.dedup.is_some();
    // The import state is saved in the same job as the import: nothing can
    // come between the journal's new rows and the record of them.
    let imported = state
        .blocking(move || {
            let mut done = import_all(&worker, &source, &csv_dir, seed, by, inputs, &earlier);
            // Kept even when a later file failed: the commits before it
            // landed.
            if let Some(dedup) = done.dedup.take() {
                let kept = keep_dedup(&worker, store.as_deref(), &source.id, dedup, had_kept, now);
                done.warnings.extend(kept);
            }
            Ok(done)
        })
        .await
        .unwrap_or_else(|error| Imported {
            problem: Some(SourceProblem::error(error.to_string())),
            ..Imported::default()
        });
    drop(dir);
    incomplete |= imported.incomplete;
    let problem = imported.problem;
    warnings.extend(imported.warnings);
    warnings.truncate(MAX_WARNINGS);
    if problem.is_none()
        && let Some(fingerprint) = fingerprint
    {
        remember(state, &id, |memory| {
            memory.fingerprint = Some(fingerprint);
            memory.retry = incomplete;
        });
    }
    Outcome {
        result: LastResult {
            imported: imported.added,
            files,
            warnings,
        },
        problem,
        incomplete,
    }
}

/// Keep `dedup`, hledger's import state after a commit of source `id`: in
/// this device's file, or in `sync-state.json` without device files or when
/// that can't be written. Answers warnings.
fn keep_dedup<H: SyncHost>(
    state: &H,
    store: Option<&DeviceStore>,
    id: &str,
    dedup: DedupState,
    had_kept: bool,
    now: i64,
) -> Vec<String> {
    let keep_here = |dedup: DedupState| {
        remember(state, id, |memory| {
            memory.dedup = (!dedup.is_empty()).then_some(dedup);
        });
    };
    let Some(store) = store else {
        keep_here(dedup);
        return Vec::new();
    };
    match store.record_commit(id, &dedup, now) {
        Ok(skipped) => {
            // What was kept here was in this import's seed, so it is in the
            // device file now.
            if had_kept {
                remember(state, id, |memory| memory.dedup = None);
            }
            skipped
        }
        Err(error) => {
            keep_here(dedup);
            vec![format!(
                "The record of what was imported couldn't be saved in the books' folder ({}). \
                 This computer keeps it and tries again on the next sync; until then, another \
                 device syncing these books may import the same rows again.",
                error.kind()
            )]
        }
    }
}

/// `since` less the recipe's `--lookback`, but never before a date the recipe
/// itself starts from: rows before that were never wanted.
fn reach_back(since: chrono::NaiveDate, recipe: &Recipe) -> chrono::NaiveDate {
    let back = since
        .checked_sub_days(chrono::Days::new(u64::from(recipe.lookback_days)))
        .unwrap_or(since);
    match recipe.since {
        Since::Date(first) => back.max(first).min(since),
        _ => back,
    }
}

/// The folder under the cache for the fetcher's own.
pub const FETCHER_DIR: &str = "fetcher";

/// Run a recipe: the CSV, and the fetcher's warnings. `since`, the day to
/// fetch from, replaces the recipe's own `--since` and is used as it is: it
/// is how far any device has fetched this source, less the recipe's
/// `--lookback` when the rules dedup by id ([`Progress::by`]). Without
/// it the fetcher reads hledger's progress beside `data_file` (the seed).
async fn fetch<H: SyncHost>(
    state: &H,
    recipe_path: &std::path::Path,
    recipe: &Recipe,
    data_file: PathBuf,
    since: Option<chrono::NaiveDate>,
) -> Result<(Vec<u8>, Vec<String>), SourceProblem> {
    let mut fetcher = Fetcher::new(profiles(state));
    if let Some(cache) = state.cache_dir() {
        fetcher = fetcher.with_cache_root(cache.join(FETCHER_DIR));
    }
    let options = RunOptions {
        // hledger's state for THIS source's data file, not the
        // `source |`-style rules file beside the recipe.
        rules_file: Some(data_file),
        since: since.map(Since::Date),
        ..RunOptions::for_recipe_file(recipe_path)
    };
    let output = fetcher
        .run(recipe, &options)
        .await
        .map_err(|error| fetch_problem(recipe, &error))?;
    let mut csv = Vec::new();
    output.write_csv(&mut csv).map_err(|error| {
        SourceProblem::error(format!("The fetched rows couldn't be written: {error}"))
    })?;
    Ok((csv, output.warnings))
}

/// A fetch failure as a problem: a refused login is `needsLogin`. A rate
/// limit, or a login that couldn't be used at all, says what it is: a new
/// login wouldn't help.
fn fetch_problem(recipe: &Recipe, error: &crate::Error) -> SourceProblem {
    let text = error.to_string();
    match (&recipe.auth, error) {
        (Some(profile), crate::Error::LoginRefused(_)) => SourceProblem::new(
            SourceProblemCode::NeedsLogin,
            format!("The login {:?} was refused: {text}", profile.0),
        )
        .hint(add_hint(&profile.0)),
        _ => SourceProblem::error(format!("The fetch failed: {text}")),
    }
}

/// What [`read_files`] read.
struct Read {
    /// The CSVs to import.
    csvs: Vec<Csv>,
    /// How many files were read.
    count: usize,
    warnings: Vec<String>,
    /// Some file couldn't be read.
    unread: bool,
}

/// Read a watch's files through the vault: CSVs as they are, `.eml` files
/// turned into one receipts CSV.
fn read_files<H: SyncHost>(
    state: &H,
    entries: &[Entry],
    kind: SourceKind,
    currency: Option<&str>,
    id: &str,
) -> Read {
    let mut warnings = Vec::new();
    let Some(location) = state.books().storage() else {
        return Read {
            csvs: Vec::new(),
            count: 0,
            warnings: vec!["No journal file is open.".to_string()],
            unread: true,
        };
    };
    let vault = location.vault();
    let root = location.root_dir();
    let cap = u64::try_from(MAX_UPLOAD_BYTES).unwrap_or(u64::MAX);
    let relative = |path: &VaultPath| -> String {
        path.segments()
            .skip(root.segments().count())
            .collect::<Vec<_>>()
            .join("/")
    };
    let mut read = Vec::new();
    for entry in entries {
        match vault.read_pinned(&entry.path, Some(cap)) {
            Ok((bytes, _)) => read.push((entry.path.clone(), bytes)),
            Err(error) => warnings.push(format!(
                "{} couldn't be read ({}).",
                relative(&entry.path),
                error.kind()
            )),
        }
    }
    let count = read.len();
    let unread = count < entries.len();
    let csvs = match kind {
        SourceKind::Csv => read
            .into_iter()
            .map(|(path, bytes)| {
                let name = path.file_name().unwrap_or("statement.csv").to_string();
                Csv {
                    name,
                    bytes,
                    ours: false,
                }
            })
            .collect(),
        _ => {
            let messages = read
                .into_iter()
                .map(
                    |(path, bytes)| ledgeline_apple_email_import::source::RawMessage {
                        origin: relative(&path),
                        bytes,
                    },
                )
                .collect();
            let symbols =
                ledgeline_apple_email_import::receipt::Symbols::storefront(currency.and_then(
                    |code| ledgeline_apple_email_import::receipt::Currency::from_code(code).ok(),
                ));
            let outcome = ledgeline_apple_email_import::process_in(messages, &symbols);
            for rejected in &outcome.rejected {
                warnings.push(SkippedReceipt::from(rejected).to_string());
            }
            if outcome.assumed_currency > 0 {
                warnings.push(format!(
                    "{} receipt(s) named no storefront, so $ was read as USD and ¥ as JPY. If \
                     that's wrong, add currency = \"CAD\" (or your storefront's code) to this \
                     source in ledgeline.toml.",
                    outcome.assumed_currency
                ));
            }
            let rows = ledgeline_apple_email_import::csv::rows(
                outcome.accepted.iter().map(|accepted| &accepted.receipt),
                false,
            );
            let mut csv = Vec::new();
            match ledgeline_apple_email_import::csv::write(&rows, &mut csv) {
                _ if rows.is_empty() => Vec::new(),
                Ok(()) => vec![Csv {
                    name: format!("{id}.csv"),
                    bytes: csv,
                    ours: true,
                }],
                Err(error) => {
                    warnings.push(format!("The receipts couldn't be written as CSV: {error}"));
                    Vec::new()
                }
            }
        }
    };
    Read {
        csvs,
        count,
        warnings,
        unread,
    }
}

/// What [`import_all`] did.
#[derive(Debug, Default)]
struct Imported {
    /// Transactions appended.
    added: usize,
    /// What stopped it, if anything.
    problem: Option<SourceProblem>,
    warnings: Vec<String>,
    /// hledger's state after the last commit; `None` when nothing was
    /// committed, so there is nothing new to keep.
    dedup: Option<DedupState>,
    /// A CSV wasn't imported though nothing stopped the run.
    incomplete: bool,
}

/// Stage `csv` for import under source `id`'s stable name.
fn stage<H: SyncHost>(state: &H, csv_name: &str, csv: &Csv) -> Result<String, super::SyncError> {
    if csv.ours {
        std::str::from_utf8(&csv.bytes)
            .map_err(|_| super::SyncError::BadRequest("the CSV isn't UTF-8".into()))
            .and_then(|text| super::import::stage_csv(state, csv_name, text))
    } else {
        super::import::stage_upload(state, &csv.name, &csv.bytes)
    }
}

/// Whether rules that dedup `by` start from a `seed` of dates: they changed
/// from dedup by date to ids since the last import.
fn changes_to_ids(seed: &DedupState, by: DedupBy) -> bool {
    matches!(by, DedupBy::Uid | DedupBy::Record) && seed.seen.is_none() && seed.latest.is_some()
}

/// The state to start from when `rules` changed from dedup by date to ids:
/// the ids of every row `seed`'s date counts as imported already. `known`
/// answers those in one CSV, as `.seen` lines. `seed` itself when nothing
/// changed over, and with a warning when `known` can't tell.
///
/// hledger's own change of kind falls short in two ways:
/// - Of several files, it records only the ids in the first with something
///   new, so the others' rows would all be imported again.
/// - On the newest date imported it takes the first rows it reads for the ones
///   it has. A fetch that now reaches back over the recipe's `--lookback` may
///   read a late row there first, and would import the other one again. The
///   source's `earlier` fetches (newest first) say which rows those were.
fn changed_over(
    seed: DedupState,
    by: DedupBy,
    inputs: &[Csv],
    earlier: impl Iterator<Item = Csv>,
    known: impl Fn(&Csv, &str) -> Option<String>,
) -> (DedupState, Option<String>) {
    let Some(latest) = seed
        .latest
        .clone()
        .filter(|_| changes_to_ids(&seed, by) && !inputs.is_empty())
    else {
        return (seed, None);
    };
    let newest = devices::parse_latest(&latest)
        .value
        .map(|latest| format!("{} ", latest.date));
    let on_newest = |line: &str| {
        newest
            .as_deref()
            .is_some_and(|newest| line.starts_with(newest))
    };
    let imported_then = earlier
        .filter_map(|csv| known(&csv, &latest))
        .find(|seen| seen.lines().any(on_newest));
    if inputs.len() == 1 && imported_then.is_none() {
        return (seed, None);
    }
    let Some(seen) = inputs
        .iter()
        .map(|csv| known(csv, &latest))
        .collect::<Option<String>>()
    else {
        return (
            seed,
            Some(
                "This source's rules now tell rows apart by id. Rows imported by date before \
                 the change may be imported again on a later sync, so check for duplicates."
                    .to_string(),
            ),
        );
    };
    let seen = match imported_then {
        Some(then) => seen
            .lines()
            .filter(|line| !on_newest(line))
            .chain(then.lines())
            .map(|line| format!("{line}\n"))
            .collect(),
        None => seen,
    };
    if seen.is_empty() {
        return (seed, None);
    }
    (
        DedupState {
            seen: Some(seen),
            latest: None,
        },
        None,
    )
}

/// Import each CSV as `<csv_dir>/<id>.csv`, in order, starting from
/// hledger's state `seed`. `earlier` is for [`changed_over`]. The caller
/// holds `import_writes`.
fn import_all<H: SyncHost>(
    state: &H,
    source: &SourceLink,
    csv_dir: &std::path::Path,
    seed: DedupState,
    by: DedupBy,
    inputs: Vec<Csv>,
    earlier: &[PathBuf],
) -> Imported {
    let mut done = Imported::default();
    let csv_name = format!("{}.csv", source.id);
    let import_of = |stage_id: String, seed: Option<DedupState>| HeadlessImport {
        stage_id,
        rules_id: source.rules.clone(),
        journal_id: source.target.clone(),
        csv_dir: csv_dir.to_path_buf(),
        csv_name: csv_name.clone(),
        seed,
    };
    let earlier = earlier.iter().filter_map(|path| {
        Some(Csv {
            name: csv_name.clone(),
            bytes: std::fs::read(path).ok()?,
            ours: true,
        })
    });
    let (seed, warning) = changed_over(seed, by, &inputs, earlier, |csv, latest| {
        // A file that can't be staged has no rows to import either.
        let Ok(stage_id) = stage(state, &csv_name, csv) else {
            return Some(String::new());
        };
        super::import::imported_by_date(state, &import_of(stage_id, None), latest)
    });
    done.warnings.extend(warning);
    // The seed goes with the first import only: after it, the folder holds
    // what the last commit left, which the next file builds on.
    let mut seed = Some(seed);
    for csv in inputs {
        let name = &csv.name;
        let stage_id = match stage(state, &csv_name, &csv) {
            Ok(id) => id,
            Err(error) => {
                done.warnings
                    .push(format!("{name} wasn't imported: {error}"));
                done.incomplete = true;
                continue;
            }
        };
        let import = import_of(stage_id, seed.take());
        match engine::import_staged(state, &import) {
            Ok(Some(staged)) => {
                done.added += staged.added;
                done.dedup = Some(staged.dedup);
            }
            Ok(None) => {}
            Err(StagedFailure::Rules(stderr)) => {
                done.problem = Some(SourceProblem::error(format!(
                    "the rules file {:?} couldn't be used: {}",
                    source.rules,
                    stderr.trim()
                )));
                break;
            }
            // Not on to the next file: by date, importing a newer one first
            // would make this one's rows look old.
            Err(StagedFailure::Conflict) => {
                done.warnings.push(format!(
                    "The journal changed while {name} was being imported; it, and any files \
                     after it, will be tried again."
                ));
                done.incomplete = true;
                break;
            }
            Err(StagedFailure::App(error)) => {
                done.problem = Some(SourceProblem::error(format!("{name}: {error}")));
                break;
            }
        }
    }
    done
}

/// This computer's `syncDismissed` for the open ledger.
pub fn dismissed_list<H: SyncHost>(state: &H) -> Vec<String> {
    state.sync_list(SyncList::Dismissed)
}

/// This computer's `syncApproved` for the open ledger.
pub fn approved_list<H: SyncHost>(state: &H) -> Vec<String> {
    state.sync_list(SyncList::Approved)
}

/// Where fetcher logins are read from: the keychain, or a fake in tests.
pub type FetcherStore = Arc<dyn crate::auth::SecretStore>;

/// One rejected receipt: `2026-10-18 MABC123XYZ` (or the email's name when
/// not even the date and order id could be read), and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedReceipt {
    pub label: String,
    pub reason: String,
}

impl From<&ledgeline_apple_email_import::Rejected> for SkippedReceipt {
    fn from(rejected: &ledgeline_apple_email_import::Rejected) -> Self {
        Self {
            label: rejected.label(),
            reason: rejected.error.to_string(),
        }
    }
}

/// "2026-10-18 MABC123XYZ wasn't imported: …", the warning a watched folder
/// gives for it.
impl std::fmt::Display for SkippedReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} wasn't imported: {}", self.label, self.reason)
    }
}
