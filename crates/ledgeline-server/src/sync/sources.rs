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
//! is imported as `<syncSourceDir>/sources/<id>/<id>.csv`: one name, one
//! folder, one dedup state per source, which the stage carries into its dry
//! run and the commit updates in place. Overlapping files import their overlap
//! once; an unchanged file re-runs to zero new rows. Ledgeline keeps no list
//! of imported files, and the user's files are never moved or changed.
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

use ledgeline_core::feeds::config::{SourceKind, SourceLink, SyncConfig};
use ledgeline_core::feeds::watch::{self, WatchError};
use ledgeline_core::vault::{Entry, VaultPath};
use ledgeline_fetcher::auth::Profiles;
use ledgeline_fetcher::config::ProfileName;
use ledgeline_fetcher::{Fetcher, Recipe, RunOptions};
use serde::{Deserialize, Serialize};

use super::auto::{self, Mode};
use super::engine::{self, StagedFailure};
use super::{link, read_state, update_state};
use crate::AppState;
use crate::import_api::{self, HeadlessImport};
use crate::stage::MAX_UPLOAD_BYTES;
use crate::ui_prefs::SyncSettings;

/// The folder under `syncSourceDir` the sources' own folders go in, apart
/// from the bank connections' (whose names are slugs too).
pub(crate) const SOURCES_FOLDER: &str = "sources";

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
    pub(crate) fn fails_run(&self) -> bool {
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
}

// ===========================================================================
// Memory (in sync-state.json)
// ===========================================================================

/// What a source remembers between runs, on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceState {
    #[serde(default)]
    pub(crate) last_run: Option<i64>,
    #[serde(default)]
    pub(crate) last_result: Option<LastResult>,
    #[serde(default)]
    pub(crate) problem: Option<SourceProblem>,
    /// A fetcher's runs by UTC day (today's only, after a run).
    #[serde(default)]
    pub(crate) runs: BTreeMap<String, u32>,
    /// A watched source's files (path, size, modified) when it last ran.
    #[serde(default)]
    pub(crate) fingerprint: Option<u64>,
}

/// The [`super::state::SyncState::sources`] key for `id` in the open ledger:
/// source ids are slugs, so two ledgers may well share one.
pub(crate) fn state_key(state: &AppState, id: &str) -> Option<String> {
    let location = state.snapshot().storage()?;
    Some(format!(
        "{}#{id}",
        location.key(location.main()).to_string_lossy()
    ))
}

fn remembered(state: &AppState, memory: &super::state::SyncState, id: &str) -> SourceState {
    state_key(state, id)
        .and_then(|key| memory.sources.get(&key).cloned())
        .unwrap_or_default()
}

fn remember(state: &AppState, id: &str, change: impl FnOnce(&mut SourceState)) {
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
pub(crate) fn dismissed_key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

/// Every source's status: its definition, what this computer remembers, and
/// what the disk and keychain say now (a missing file, a login not on this
/// computer). Reads the keychain; runs nothing.
pub(crate) fn statuses(
    state: &AppState,
    ctx: &link::Context,
    config: &SyncConfig,
    memory: &super::state::SyncState,
    dismissed: &[String],
) -> Vec<SourceStatus> {
    let approved = approved_list(state);
    config
        .sources
        .iter()
        .map(|source| {
            let live = check(state, ctx, source, &approved).err();
            status_of(
                source,
                &remembered(state, memory, &source.id),
                live,
                dismissed,
            )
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
    }
}

// ===========================================================================
// Checking a source's paths
// ===========================================================================

/// A source whose paths all resolved, with what its run reads.
struct Ready {
    source: SourceLink,
    input: Input,
    /// `<syncSourceDir>/sources/<id>`, journal-relative.
    folder: String,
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
fn check(
    state: &AppState,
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
    import_api::resolve_rules(discovery, &source.rules)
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
            // Oldest first, so date-based dedup sees statements in the order
            // they were saved.
            watched
                .files
                .sort_by(|a, b| (a.modified, a.path.as_str()).cmp(&(b.modified, b.path.as_str())));
            Input::Files(watched.files)
        }
    };
    let settings = crate::ui_prefs::sync_settings(state);
    Ok(Ready {
        source: source.clone(),
        input,
        folder: format!("{}/{SOURCES_FOLDER}/{}", settings.source_dir, source.id),
    })
}

/// A fetcher's recipe, read.
struct Loaded {
    /// Its real path on this computer's disk.
    path: PathBuf,
    recipe: Box<Recipe>,
    /// What an approval of it binds to ([`recipe_fingerprint`]).
    fingerprint: String,
}

/// Resolve `source`'s recipe inside the journal's folder, read it, and
/// fingerprint it. Touches neither the keychain nor the network.
fn load_recipe(
    location: &crate::location::JournalLocation,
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
) -> Result<String, ledgeline_fetcher::Error> {
    use sha2::{Digest, Sha256};
    let dir = local.parent().unwrap_or(std::path::Path::new(""));
    let expanded = ledgeline_fetcher::args::expand(&[format!("@{}", local.display())], dir)?;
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
fn approval_key(id: &str, fingerprint: &str) -> String {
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
fn profiles(state: &AppState) -> Profiles {
    // Never the LEDGELINE_FETCHER_TOKEN_* environment: inside the app a
    // login is the keychain's, so what runs is what the user set up.
    Profiles::new(state.sync().fetcher_store()).with_env(|_| None)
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
fn check_login(state: &AppState, profile: &ProfileName) -> Result<(), SourceProblem> {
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
pub(crate) async fn run(
    state: &AppState,
    now: i64,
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
        if wanted && let Some(status) = run_one(state, now, mode, source, settings).await {
            out.push(status);
        }
    }
    out
}

/// What one source's run produced, before it is recorded.
struct Outcome {
    result: LastResult,
    problem: Option<SourceProblem>,
}

/// Run one source. `None` when auto sync had nothing to do for it (not due,
/// unchanged, not on this device): nothing is recorded then.
async fn run_one(
    state: &AppState,
    now: i64,
    mode: Mode,
    source: &SourceLink,
    settings: &SyncSettings,
) -> Option<SourceStatus> {
    let auto = mode == Mode::Auto;
    let worker = state.clone();
    let wanted = source.clone();
    let checked = super::blocking(move || {
        let snapshot = worker.snapshot();
        let ctx = link::Context::of(&worker, &snapshot);
        let memory = read_state(&worker);
        let approved = approved_list(&worker);
        Ok((
            check(&worker, &ctx, &wanted, &approved).map_err(Box::new),
            remembered(&worker, &memory, &wanted.id),
        ))
    })
    .await;
    let (checked, before) = match checked {
        Ok(checked) => checked,
        Err(error) => (
            Err(Box::new(SourceProblem::error(error.to_string()))),
            SourceState::default(),
        ),
    };

    let outcome = match checked {
        Err(problem) if problem.code.is_state() && auto => return None,
        // Already recorded: the five-minute tick has nothing new to say.
        Err(problem) if auto && before.problem.as_ref() == Some(&*problem) => return None,
        Err(problem) => Outcome {
            result: LastResult::default(),
            problem: Some(*problem),
        },
        Ok(_) if !state.editing_enabled() => {
            if auto {
                return None;
            }
            Outcome {
                result: LastResult::default(),
                problem: Some(SourceProblem::error(
                    "This ledger is open read-only, so nothing can be imported.",
                )),
            }
        }
        Ok(ready) => {
            if auto && !due(&ready, &before, now, settings) {
                return None;
            }
            run_ready(state, now, mode, ready, &before).await
        }
    };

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
    Some(status_of(
        source,
        &remembered(state, &memory, &source.id),
        outcome.problem,
        &dismissed,
    ))
}

/// Whether auto sync should run `ready` now.
fn due(ready: &Ready, before: &SourceState, now: i64, settings: &SyncSettings) -> bool {
    match &ready.input {
        Input::Recipe { .. } => {
            let every = i64::from(settings.every_hours.max(1)) * 3_600;
            let rested = before.last_run.is_none_or(|last| now - last >= every);
            let runs = before.runs.get(&auto::utc_day(now)).copied().unwrap_or(0);
            rested && runs < auto::AUTO_MAX
        }
        Input::Files(files) => before.fingerprint != Some(fingerprint(files)),
    }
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

/// Fetch or read, then import under the import lock.
async fn run_ready(
    state: &AppState,
    now: i64,
    mode: Mode,
    ready: Ready,
    before: &SourceState,
) -> Outcome {
    let mut warnings = Vec::new();
    let id = ready.source.id.clone();
    // The CSVs to import, in order.
    let mut inputs: Vec<Csv> = Vec::new();
    let files;
    match &ready.input {
        Input::Recipe { path, recipe } => {
            let today = auto::utc_day(now);
            let runs = before.runs.get(&today).copied().unwrap_or(0);
            if mode == Mode::Manual && runs >= auto::MANUAL_MAX {
                return Outcome {
                    result: LastResult::default(),
                    problem: Some(SourceProblem::error(format!(
                        "This fetcher has already run {runs} times today; try again tomorrow."
                    ))),
                };
            }
            // Counted before the network, like a bank request.
            remember(state, &id, |memory| {
                *memory.runs.entry(today).or_insert(0) += 1;
            });
            let data_file = match data_file_path(state, &ready.folder, &id) {
                Ok(path) => path,
                Err(problem) => {
                    return Outcome {
                        result: LastResult::default(),
                        problem: Some(problem),
                    };
                }
            };
            match fetch(state, path, recipe, data_file).await {
                Ok((csv, notes)) => {
                    warnings.extend(notes);
                    files = 1;
                    inputs.push(Csv {
                        name: format!("{id}.csv"),
                        bytes: csv,
                        ours: true,
                    });
                }
                Err(problem) => {
                    return Outcome {
                        result: LastResult::default(),
                        problem: Some(problem),
                    };
                }
            }
        }
        Input::Files(entries) => {
            let worker = state.clone();
            let entries = entries.clone();
            let kind = ready.source.kind;
            let id = id.clone();
            let read = super::blocking(move || Ok(read_files(&worker, &entries, kind, &id))).await;
            match read {
                Ok((read, count, notes)) => {
                    inputs = read;
                    files = count;
                    warnings.extend(notes);
                }
                Err(error) => {
                    return Outcome {
                        result: LastResult::default(),
                        problem: Some(SourceProblem::error(error.to_string())),
                    };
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
    let folder = ready.folder.clone();
    let imported = super::blocking(move || Ok(import_all(&worker, &source, &folder, inputs))).await;
    let (imported, problem, notes) = match imported {
        Ok(done) => done,
        Err(error) => (0, Some(SourceProblem::error(error.to_string())), Vec::new()),
    };
    warnings.extend(notes);
    warnings.truncate(MAX_WARNINGS);
    if problem.is_none()
        && let Some(fingerprint) = fingerprint
    {
        remember(state, &id, |memory| memory.fingerprint = Some(fingerprint));
    }
    Outcome {
        result: LastResult {
            imported,
            files,
            warnings,
        },
        problem,
    }
}

/// The real path of `<folder>/<id>.csv` (which may not exist yet): where
/// hledger keeps this source's dedup state, and so what a fetcher's
/// `--since=latest` reads.
fn data_file_path(state: &AppState, folder: &str, id: &str) -> Result<PathBuf, SourceProblem> {
    let location = state
        .snapshot()
        .storage()
        .ok_or_else(|| SourceProblem::error("No journal file is open."))?;
    let settings = crate::ui_prefs::sync_settings(state);
    let dir = engine::books_folder(&location, folder, &settings.source_dir)
        .map_err(|problem| SourceProblem::error(problem.message))?;
    let local = location.vault().local_path(&dir).ok_or_else(|| {
        SourceProblem::error("The sync source folder isn't on this computer's disk.")
    })?;
    Ok(local.join(format!("{id}.csv")))
}

/// Run a recipe: the CSV, and the fetcher's warnings.
async fn fetch(
    state: &AppState,
    recipe_path: &std::path::Path,
    recipe: &Recipe,
    data_file: PathBuf,
) -> Result<(Vec<u8>, Vec<String>), SourceProblem> {
    let mut fetcher = Fetcher::new(profiles(state));
    if let Some(cache) = &state.app_dirs().cache_dir {
        fetcher = fetcher.with_cache_root(cache.join("fetcher"));
    }
    let options = RunOptions {
        // hledger's state for THIS source's data file, not the
        // `source |`-style rules file beside the recipe.
        rules_file: Some(data_file),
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

/// A fetch failure as a problem: a refused login is `needsLogin`.
fn fetch_problem(recipe: &Recipe, error: &ledgeline_fetcher::Error) -> SourceProblem {
    let text = error.to_string();
    let refused = matches!(error, ledgeline_fetcher::Error::Auth(_))
        || (matches!(error, ledgeline_fetcher::Error::Http(_))
            && (text.contains(" returned 401") || text.contains(" returned 403")));
    match (&recipe.auth, refused) {
        (Some(profile), true) => SourceProblem::new(
            SourceProblemCode::NeedsLogin,
            format!("The login {:?} was refused: {text}", profile.0),
        )
        .hint(add_hint(&profile.0)),
        _ => SourceProblem::error(format!("The fetch failed: {text}")),
    }
}

/// Read a watch's files through the vault: CSVs as they are, `.eml` files
/// turned into one receipts CSV. Answers the CSVs to import, how many files
/// were read, and warnings.
fn read_files(
    state: &AppState,
    entries: &[Entry],
    kind: SourceKind,
    id: &str,
) -> (Vec<Csv>, usize, Vec<String>) {
    let mut warnings = Vec::new();
    let Some(location) = state.snapshot().storage() else {
        return (Vec::new(), 0, vec!["No journal file is open.".to_string()]);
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
    match kind {
        SourceKind::Csv => (
            read.into_iter()
                .map(|(path, bytes)| {
                    let name = path.file_name().unwrap_or("statement.csv").to_string();
                    Csv {
                        name,
                        bytes,
                        ours: false,
                    }
                })
                .collect(),
            count,
            warnings,
        ),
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
            let outcome = ledgeline_apple_email_import::process(messages);
            for rejected in &outcome.rejected {
                warnings.push(format!(
                    "{} wasn't imported: {}",
                    rejected.label(),
                    rejected.error
                ));
            }
            let rows = ledgeline_apple_email_import::csv::rows(
                outcome.accepted.iter().map(|accepted| &accepted.receipt),
                false,
            );
            if rows.is_empty() {
                return (Vec::new(), count, warnings);
            }
            let mut csv = Vec::new();
            if let Err(error) = ledgeline_apple_email_import::csv::write(&rows, &mut csv) {
                warnings.push(format!("The receipts couldn't be written as CSV: {error}"));
                return (Vec::new(), count, warnings);
            }
            (
                vec![Csv {
                    name: format!("{id}.csv"),
                    bytes: csv,
                    ours: true,
                }],
                count,
                warnings,
            )
        }
    }
}

/// Import each CSV as `<folder>/<id>.csv`, in order. The caller holds
/// `import_writes`. Answers transactions appended, the problem that stopped
/// it (if any), and warnings.
fn import_all(
    state: &AppState,
    source: &SourceLink,
    folder: &str,
    inputs: Vec<Csv>,
) -> (usize, Option<SourceProblem>, Vec<String>) {
    let mut added = 0;
    let mut warnings = Vec::new();
    if inputs.is_empty() {
        return (0, None, warnings);
    }
    if let Err(error) = import_api::resolve_hledger(state.app_dirs()) {
        return (
            0,
            Some(SourceProblem::error(format!(
                "hledger isn't available: {error}"
            ))),
            warnings,
        );
    }
    // The source's own folder, where its stable data file and hledger's dedup
    // state live: resolved inside the journal's folder, then created.
    let made = state
        .snapshot()
        .storage()
        .ok_or_else(|| SourceProblem::error("No journal file is open."))
        .and_then(|location| {
            let settings = crate::ui_prefs::sync_settings(state);
            engine::books_folder(&location, folder, &settings.source_dir)
                .map_err(|problem| SourceProblem::error(problem.message))
        });
    if let Err(problem) = made {
        return (0, Some(problem), warnings);
    }
    let csv_path = format!("{folder}/{}.csv", source.id);
    for Csv { name, bytes, ours } in inputs {
        let staged = if ours {
            String::from_utf8(bytes)
                .map_err(|_| crate::error::AppError::BadRequest("the CSV isn't UTF-8".into()))
                .and_then(|csv| {
                    import_api::stage_headless(state, &format!("{}.csv", source.id), &csv)
                })
        } else {
            import_api::stage_headless_upload(state, &name, &bytes)
        };
        let stage_id = match staged {
            Ok(id) => id,
            Err(error) => {
                warnings.push(format!("{name} wasn't imported: {error}"));
                continue;
            }
        };
        let import = HeadlessImport {
            stage_id,
            rules_id: source.rules.clone(),
            csv_path: csv_path.clone(),
            journal_id: source.target.clone(),
        };
        match engine::import_staged(state, &import) {
            Ok(Some((count, _))) => added += count,
            Ok(None) => {}
            Err(StagedFailure::Rules(stderr)) => {
                return (
                    added,
                    Some(SourceProblem::error(format!(
                        "hledger couldn't use the rules file {:?}: {}",
                        source.rules,
                        stderr.trim()
                    ))),
                    warnings,
                );
            }
            Err(StagedFailure::Conflict) => {
                warnings.push(format!(
                    "The journal changed while {name} was being imported; it will be tried again \
                     next time."
                ));
            }
            Err(StagedFailure::App(error)) => {
                return (
                    added,
                    Some(SourceProblem::error(format!("{name}: {error}"))),
                    warnings,
                );
            }
        }
    }
    (added, None, warnings)
}

/// This computer's `syncDismissed` for the open ledger.
pub(crate) fn dismissed_list(state: &AppState) -> Vec<String> {
    pref_list(state, crate::ui_prefs::SYNC_DISMISSED)
}

/// This computer's `syncApproved` for the open ledger.
fn approved_list(state: &AppState) -> Vec<String> {
    pref_list(state, crate::ui_prefs::SYNC_APPROVED)
}

/// A list preference's entries, for the open ledger.
fn pref_list(state: &AppState, key: &str) -> Vec<String> {
    crate::ui_prefs::current(state)
        .prefs()
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Where fetcher logins are read from: the keychain, or a fake in tests.
pub(crate) type FetcherStore = Arc<dyn ledgeline_fetcher::auth::SecretStore>;

// ===========================================================================
// Routes
// ===========================================================================

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use ledgeline_core::feeds::config as feed_config;

use super::{SyncReply, blocking, now_seconds, read_config, writable, write_config};
use crate::edit_api::json_body;
use crate::error::AppError;

/// The rules file for Apple receipt CSVs, as the crate ships it.
const APPLE_RULES: &str = ledgeline_apple_email_import::EXAMPLE_RULES;

/// `{"ok": true}`, for the routes with nothing else to say.
fn ok() -> Response {
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// The status of source `id` as `GET /api/sync/status` reports it.
fn one_status(state: &AppState, id: &str) -> Result<SourceStatus, AppError> {
    super::status(state, now_seconds())?
        .sources
        .into_iter()
        .find(|source| source.id == id)
        .ok_or_else(|| AppError::NotFound(format!("no sync source {id:?}")))
}

fn kind_of(text: &str) -> Result<SourceKind, AppError> {
    SourceKind::parse(text).ok_or_else(|| {
        AppError::BadRequest(format!(
            "{text:?} isn't a source kind (fetcher, csv or apple-email)"
        ))
    })
}

/// `""` and absent both mean "none".
fn non_empty(text: Option<String>) -> Option<String> {
    text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreateBody {
    kind: String,
    label: String,
    #[serde(default)]
    recipe: Option<String>,
    #[serde(default)]
    watch: Option<String>,
    rules: String,
    target: String,
    #[serde(default)]
    enabled: Option<bool>,
}

/// `POST /api/sync/sources`: add a source. Its id is the label's slug, made
/// unique among this ledger's sources.
pub(crate) async fn create_route(
    State(state): State<AppState>,
    payload: Result<Json<CreateBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let kind = kind_of(&body.kind)?;
        let label = ledgeline_core::feeds::sanitize(&body.label);
        if label.is_empty() {
            return Err(AppError::BadRequest("a source needs a name".to_string()));
        }
        let (config, _) = read_config(&worker)?;
        let base = super::slug(&label);
        let id = (1..1000)
            .map(|n| {
                if n == 1 {
                    base.clone()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|id| config.source(id).is_none())
            .ok_or_else(|| AppError::Conflict("too many sources with this name".to_string()))?;
        let source = SourceLink {
            id: id.clone(),
            kind,
            label,
            recipe: non_empty(body.recipe),
            watch: non_empty(body.watch),
            rules: body.rules.trim().to_string(),
            target: body.target.trim().to_string(),
            enabled: body.enabled.unwrap_or(true),
        };
        write_config(&worker, |text| feed_config::upsert_source(text, &source))?;
        approve_as_saved(&worker, &source)?;
        one_status(&worker, &id)
    })
    .await?;
    Ok(Json(answer).into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PatchBody {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    recipe: Option<String>,
    #[serde(default)]
    watch: Option<String>,
    #[serde(default)]
    rules: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
}

/// `PATCH /api/sync/sources/{id}`: change some of a source's fields. An
/// empty `recipe` or `watch` removes it.
pub(crate) async fn patch_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<PatchBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let patch = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let (config, _) = read_config(&worker)?;
        let mut source = config
            .source(&id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no sync source {id:?}")))?;
        let chose_what_runs = patch.kind.is_some() || patch.recipe.is_some();
        if let Some(kind) = &patch.kind {
            source.kind = kind_of(kind)?;
        }
        if let Some(label) = &patch.label {
            let label = ledgeline_core::feeds::sanitize(label);
            if label.is_empty() {
                return Err(AppError::BadRequest("a source needs a name".to_string()));
            }
            source.label = label;
        }
        if patch.recipe.is_some() {
            source.recipe = non_empty(patch.recipe);
        }
        if patch.watch.is_some() {
            source.watch = non_empty(patch.watch);
        }
        if let Some(rules) = patch.rules {
            source.rules = rules.trim().to_string();
        }
        if let Some(target) = patch.target {
            source.target = target.trim().to_string();
        }
        if let Some(enabled) = patch.enabled {
            source.enabled = enabled;
        }
        write_config(&worker, |text| feed_config::upsert_source(text, &source))?;
        // Only when this edit chose what runs: renaming or pausing a fetcher
        // someone else added doesn't vouch for its recipe.
        if chose_what_runs {
            approve_as_saved(&worker, &source)?;
        }
        one_status(&worker, &id)
    })
    .await?;
    Ok(Json(answer).into_response())
}

/// `DELETE /api/sync/sources/{id}`: stop importing from it. Its folder of
/// imported data (and hledger's dedup state there) stays.
pub(crate) async fn delete_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let worker = state.clone();
    blocking(move || {
        let (config, _) = read_config(&worker)?;
        if config.source(&id).is_none() {
            return Err(AppError::NotFound(format!("no sync source {id:?}")));
        }
        write_config(&worker, |text| feed_config::remove_source(text, &id))?;
        if let Some(key) = state_key(&worker, &id) {
            update_state(&worker, |memory| {
                memory.sources.remove(&key);
            });
        }
        // A source added again under this id is a new question.
        let mut approved = approved_list(&worker);
        let before = approved.len();
        approved.retain(|entry| !is_approval_of(entry, &id));
        if approved.len() != before {
            save_approved(&worker, approved)?;
        }
        Ok(())
    })
    .await?;
    Ok(ok())
}

/// `POST /api/sync/sources/{id}/run`: run this one source now, as **Sync
/// now** would (a disabled one too: it was asked for by name).
pub(crate) async fn run_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let reader = state.clone();
    let wanted = id.clone();
    blocking(move || {
        read_config(&reader)?
            .0
            .source(&wanted)
            .map(|_| ())
            .ok_or_else(|| AppError::NotFound(format!("no sync source {wanted:?}")))
    })
    .await?;
    let ran = engine::run(
        &state,
        now_seconds(),
        &engine::Request {
            mode: Mode::Manual,
            connection: None,
            accounts: Vec::new(),
            reuse_preview: false,
            sources: engine::Sources::Only(id.clone()),
        },
    )
    .await;
    let answer = match ran.sources.into_iter().find(|source| source.id == id) {
        Some(status) => status,
        None => {
            let worker = state.clone();
            blocking(move || one_status(&worker, &id)).await?
        }
    };
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
pub(crate) struct FilesQuery {
    kind: String,
}

/// `GET /api/sync/sources/files?kind=largs|rules|csv|eml`: the journal-relative
/// files of that kind a source's setup may pick, sorted.
pub(crate) async fn files_route(
    State(state): State<AppState>,
    Query(query): Query<FilesQuery>,
) -> Result<Response, SyncReply> {
    let worker = state.clone();
    let files = blocking(move || {
        let snapshot = worker.snapshot();
        let Some(location) = snapshot.storage() else {
            return Ok(Vec::new());
        };
        let pick = match query.kind.as_str() {
            "largs" => watch::PickKind::Recipe,
            "csv" => watch::PickKind::Csv,
            "eml" => watch::PickKind::Email,
            "rules" => {
                let discovery = ledgeline_core::rules::discover_in(
                    Arc::clone(location.vault()),
                    location.main(),
                );
                return Ok(discovery.files.iter().map(|file| file.id.clone()).collect());
            }
            other => {
                return Err(AppError::BadRequest(format!(
                    "{other:?} isn't a file kind (largs, rules, csv or eml)"
                )));
            }
        };
        Ok(watch::candidates(
            &**location.vault(),
            location.main(),
            pick,
        ))
    })
    .await?;
    Ok(Json(files).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AppleRulesBody {
    path: String,
}

/// `POST /api/sync/sources/apple-rules` `{path}`: write the bundled Apple
/// receipts rules file at `path` (journal-relative, `*.rules`, in a folder
/// that exists) unless something is already there. Answers `{path}`, the file
/// written or already present.
pub(crate) async fn apple_rules_route(
    State(state): State<AppState>,
    payload: Result<Json<AppleRulesBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    writable(&state)?;
    let body = json_body(payload)?;
    let worker = state.clone();
    let path = blocking(move || {
        let path = body.path.trim().to_string();
        feed_config::check_books_path("path", &path, false).map_err(AppError::BadRequest)?;
        let snapshot = worker.snapshot();
        let location = snapshot
            .storage()
            .ok_or_else(|| AppError::BadRequest("No journal file is open.".to_string()))?;
        let discovery =
            ledgeline_core::rules::discover_in(Arc::clone(location.vault()), location.main());
        if discovery.resolve(&path).is_some() {
            return Ok(path);
        }
        let refused = |why: &str| AppError::BadRequest(format!("{path:?} {why}"));
        let new = discovery.resolve_new(&path).map_err(|refusal| {
            use ledgeline_core::rules::CreateRefusal;
            match refusal {
                CreateRefusal::Exists => refused("already exists but isn't a rules file"),
                CreateRefusal::DirectoryMissing => {
                    refused("is in a folder that doesn't exist; create the folder first")
                }
                _ => refused("isn't a place for a rules file (a `.rules` name inside the books)"),
            }
        })?;
        match new
            .vault()
            .create_new_shared(new.vault_path(), APPLE_RULES.as_bytes())
        {
            Ok(_) => Ok(path),
            // Lost a race with another writer: something is there now.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(path),
            Err(error) => Err(AppError::Internal(format!(
                "the rules file couldn't be written: {}",
                error.kind()
            ))),
        }
    })
    .await?;
    Ok(Json(serde_json::json!({ "path": path })).into_response())
}

/// Whether `entry` of `syncApproved` is source `id`'s.
fn is_approval_of(entry: &str, id: &str) -> bool {
    entry
        .strip_prefix(id)
        .is_some_and(|rest| rest.starts_with(':'))
}

/// Replace this ledger's `syncApproved` with `list`.
fn save_approved(state: &AppState, list: Vec<String>) -> Result<(), AppError> {
    let patch = crate::ui_prefs::Patch::from_json(
        crate::ui_prefs::SCHEMA,
        &serde_json::json!({ crate::ui_prefs::SYNC_APPROVED: list }),
    )
    .map_err(AppError::from)?;
    crate::ui_prefs::apply(state, &patch)?;
    Ok(())
}

/// Approve source `id` at `fingerprint` on this computer, in place of any
/// earlier approval of it.
fn approve(state: &AppState, id: &str, fingerprint: &str) -> Result<(), AppError> {
    let mut list = approved_list(state);
    list.retain(|entry| !is_approval_of(entry, id));
    list.push(approval_key(id, fingerprint));
    save_approved(state, list)
}

/// A fetcher saved through this computer's own UI runs here: approve its
/// recipe as it is now. A recipe that can't be read yet stays unapproved
/// (its status says what is wrong first).
fn approve_as_saved(state: &AppState, source: &SourceLink) -> Result<(), AppError> {
    if source.kind != SourceKind::Fetcher {
        return Ok(());
    }
    let Some(location) = state.snapshot().storage() else {
        return Ok(());
    };
    match load_recipe(&location, source) {
        Ok(loaded) => approve(state, &source.id, &loaded.fingerprint),
        Err(_) => Ok(()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ApproveBody {
    /// The fingerprint the user was shown (`problem.fingerprint`).
    fingerprint: String,
}

/// `POST /api/sync/sources/{id}/approve` `{fingerprint}`: allow a fetcher
/// to run on this computer. Saved to the global `ui-prefs.toml`
/// (`syncApproved`, per ledger), never to the shared `ledgeline.toml`.
/// Refused (409) when the recipe no longer matches `fingerprint`: what is
/// approved is what the user saw. Answers the source's status.
pub(crate) async fn approve_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<ApproveBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    let body = json_body(payload)?;
    let worker = state.clone();
    let answer = blocking(move || {
        let (config, _) = read_config(&worker)?;
        let source = config
            .source(&id)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("no sync source {id:?}")))?;
        if source.kind != SourceKind::Fetcher {
            return Err(AppError::BadRequest(
                "only a fetcher needs approval to run".to_string(),
            ));
        }
        let location = worker
            .snapshot()
            .storage()
            .ok_or_else(|| AppError::BadRequest("No journal file is open.".to_string()))?;
        let loaded = load_recipe(&location, &source)
            .map_err(|problem| AppError::Conflict(problem.message))?;
        if loaded.fingerprint != body.fingerprint.trim() {
            return Err(AppError::Conflict(
                "The recipe changed after it was shown; look at it again before allowing it."
                    .to_string(),
            ));
        }
        approve(&worker, &id, &loaded.fingerprint)?;
        one_status(&worker, &id)
    })
    .await?;
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DismissBody {
    kind: String,
    id: String,
    dismissed: bool,
}

/// `POST /api/sync/dismiss` `{kind: "connection"|"source", id, dismissed}`:
/// stop (or resume) mentioning a connection or source on this computer.
/// Saved to the global `ui-prefs.toml` (`syncDismissed`, per ledger), never
/// to the shared `ledgeline.toml`.
pub(crate) async fn dismiss_route(
    State(state): State<AppState>,
    payload: Result<Json<DismissBody>, JsonRejection>,
) -> Result<Response, SyncReply> {
    let body = json_body(payload)?;
    let worker = state.clone();
    blocking(move || {
        if !matches!(body.kind.as_str(), "connection" | "source") {
            return Err(AppError::BadRequest(
                "`kind` is \"connection\" or \"source\"".to_string(),
            ));
        }
        let safe = (1..=64).contains(&body.id.len())
            && body
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !safe {
            return Err(AppError::BadRequest(format!("{:?} isn't an id", body.id)));
        }
        let entry = dismissed_key(&body.kind, &body.id);
        let mut list = dismissed_list(&worker);
        list.retain(|item| *item != entry);
        if body.dismissed {
            list.push(entry);
        }
        let patch = crate::ui_prefs::Patch::from_json(
            crate::ui_prefs::SCHEMA,
            &serde_json::json!({ crate::ui_prefs::SYNC_DISMISSED: list }),
        )
        .map_err(AppError::from)?;
        crate::ui_prefs::apply(&worker, &patch)?;
        Ok(())
    })
    .await?;
    Ok(ok())
}

/// The `/api/sync/sources/*` and `/api/sync/dismiss` routes.
pub(crate) fn routes() -> axum::Router<AppState> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/api/sync/sources", post(create_route))
        .route("/api/sync/sources/files", get(files_route))
        .route("/api/sync/sources/apple-rules", post(apple_rules_route))
        .route(
            "/api/sync/sources/{id}",
            axum::routing::patch(patch_route).delete(delete_route),
        )
        .route("/api/sync/sources/{id}/run", post(run_route))
        .route("/api/sync/sources/{id}/approve", post(approve_route))
        .route("/api/sync/dismiss", post(dismiss_route))
}
