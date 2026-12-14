//! Report authoring: the journals a report reads, written
//! relative to it; rename/move; the guided builder's view of the books; the
//! entries behind a block. Thin routes over `reporter_core::edit`, merged into
//! the editor's (token) routes. Writes are Revision-checked like the editor's
//! and announced at once ([`super::editor::announce`]).
//!
//! | Route | Answers |
//! | --- | --- |
//! | `GET /api/editor/journals?path=` | the folder's standalone journals, the main ones, and the report's |
//! | `PUT /api/editor/journals` | `{path, journals, revision}`: set `journal:` (root-relative in, report-relative written) |
//! | `POST /api/editor/journals/relative` | `{path, revision}`: rewrite `/x` entries relative to the report |
//! | `POST /api/editor/rename` | `{path, to, revision}`: rename or move the report, all or nothing |
//! | `GET /api/editor/folders` | folders a report may go in (not hidden, no build output) |
//! | `GET /api/editor/books?path=` | the builder's accounts, commodities, tags and trackers |
//! | `POST /api/blocks/entries` | `{path, id}`: the transactions behind a block (`print`, allowlisted) |

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ledgeline_core::vault::VaultPath;
use ledgeline_shell::security::no_store_json;
use reporter_core::edit::Edited;
use reporter_core::edit::create::{BookAccount, Books, tracker_blocks};
use reporter_core::edit::journal::{self, entries_for};
use reporter_core::edit::store::{self, Saved};
use reporter_core::report::{Frontmatter, Report};
use serde::Deserialize;
use serde_json::json;

use super::AppState;
use super::api::{ApiError, ApiResult, blocking, body, open_folder};
use super::blocks;
use super::editor::{
    announce, books_and_tags, edit_error, embed_blocks, opened, saved_json, snapshot_prefs,
    store_error, wants_snapshots, write,
};
use super::folder::OpenFolder;

/// How deep, and how many, folders the new-report and rename dialogs offer.
const FOLDER_DEPTH: usize = 6;
const FOLDER_LIMIT: usize = 500;

/// Folders never offered: build output and dependencies.
const SKIPPED_FOLDERS: &[&str] = &["node_modules", "target", "build", "dist", "result"];

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/editor/journals", get(journals).put(set_journals))
        .route("/api/editor/journals/relative", post(make_relative))
        .route("/api/editor/rename", post(rename))
        .route("/api/editor/folders", get(folders))
        .route("/api/editor/books", get(books))
        .route("/api/blocks/entries", post(entries))
}

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

fn context(query: &PathQuery) -> Result<Option<VaultPath>, ApiError> {
    Ok(query
        .path
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(blocks::report_path)
        .transpose()?)
}

// ---- journals ---------------------------------------------------------------

/// The folder's standalone journals (what the checklist offers), its main
/// ones (ticked for a new report), and the report's own: as resolved, as
/// written, and the `/x` entries among them.
async fn journals(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let report = context(&query)?;
    blocking(move || {
        let root = folder.report_root();
        let standalone: Vec<String> = root
            .standalone_journals()
            .iter()
            .map(ToString::to_string)
            .collect();
        let main: Vec<String> = root
            .main_journals()
            .iter()
            .map(ToString::to_string)
            .collect();
        let (current, entries, root_based) = match &report {
            Some(path) => {
                let report = blocks::load(&folder, path)?;
                let current = root
                    .resolve_journals(path, &report.frontmatter)
                    .map(|j| j.paths.iter().map(ToString::to_string).collect())
                    .unwrap_or_default();
                (
                    current,
                    report.frontmatter.journals.clone(),
                    journal::root_based(&report.frontmatter),
                )
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        Ok(no_store_json(json!({
            "journals": standalone,
            "main": main,
            "current": current,
            "entries": entries,
            "rootBased": root_based,
        })))
    })
    .await
}

/// `journals` (root-relative, as the checklist lists them) as vault paths,
/// each a journal file inside the folder.
pub(super) fn chosen(journals: &[String]) -> Result<Vec<VaultPath>, ApiError> {
    journals
        .iter()
        .map(|j| {
            let path = VaultPath::new(j.trim_start_matches('/'))
                .map_err(|e| ApiError::bad_request(format!("journal {j}: {e}")))?;
            let named = path
                .file_name()
                .is_some_and(reporter_core::root::is_journal_name);
            if path.is_outside() || !named {
                return Err(ApiError::bad_request(format!(
                    "journal {j}: choose one of the folder's journals"
                )));
            }
            Ok(path)
        })
        .collect()
}

/// `text` with `journal:` naming `journals` relative to the report at
/// `path`, checked to resolve through the same guards a hand-written entry
/// meets (the pre-flight still runs before hledger).
fn with_journals(
    folder: &OpenFolder,
    path: &VaultPath,
    text: &str,
    journals: &[VaultPath],
) -> Result<String, ApiError> {
    let dir = path.parent().unwrap_or_default();
    let entries = entries_for(&dir, journals);
    let out = journal::set_entries(text, &entries).map_err(edit_error)?;
    if !entries.is_empty() {
        let frontmatter = Frontmatter::parse(&out, &mut Vec::new());
        folder
            .report_root()
            .resolve_journals(path, &frontmatter)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    Ok(out)
}

#[derive(Deserialize)]
struct SetJournalsBody {
    path: String,
    journals: Vec<String>,
    revision: String,
}

async fn set_journals(
    State(state): State<AppState>,
    payload: Result<Json<SetJournalsBody>, JsonRejection>,
) -> ApiResult {
    let SetJournalsBody {
        path,
        journals,
        revision,
    } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let journals = chosen(&journals)?;
        let opened = opened(&folder, &path, &revision)?;
        let text = with_journals(&folder, &path, &opened.text, &journals)?;
        let saved = write(&folder, &path, &opened, &Edited { text, id: None })?;
        Ok(no_store_json(saved_json(&path, &saved, None)))
    })
    .await;
    announce(&written, answer.is_ok()).await;
    answer
}

#[derive(Deserialize)]
struct RevisionBody {
    path: String,
    revision: String,
}

async fn make_relative(
    State(state): State<AppState>,
    payload: Result<Json<RevisionBody>, JsonRejection>,
) -> ApiResult {
    let RevisionBody { path, revision } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let written = (Arc::clone(&folder), path.clone());
    let answer = blocking(move || {
        let opened = opened(&folder, &path, &revision)?;
        let text = journal::make_relative(&opened.text, &path).map_err(edit_error)?;
        let saved = write(&folder, &path, &opened, &Edited { text, id: None })?;
        Ok(no_store_json(saved_json(&path, &saved, None)))
    })
    .await;
    announce(&written, answer.is_ok()).await;
    answer
}

// ---- rename / move ----------------------------------------------------------

#[derive(Deserialize)]
struct RenameBody {
    path: String,
    /// The new root-relative path (`reports/q4/health.md`).
    to: String,
    revision: String,
}

async fn rename(
    State(state): State<AppState>,
    payload: Result<Json<RenameBody>, JsonRejection>,
) -> ApiResult {
    let RenameBody { path, to, revision } = body(payload)?;
    let folder = open_folder(&state)?;
    let from = blocks::report_path(&path)?;
    let to = blocks::report_path(to.trim_start_matches('/'))?;
    let engines = state.engines();
    let prefs = snapshot_prefs(&state);
    let moved_from = (Arc::clone(&folder), from.clone());
    let moved_to = (Arc::clone(&folder), to.clone());
    let answer = blocking(move || {
        let opened = opened(&folder, &from, &revision)?;
        let moved = store::rename(folder.report_root(), &from, &opened, &to).map_err(store_error)?;
        // The view picked in the app follows the report.
        let view = folder.views().get(from.as_str());
        folder.views().set(from.as_str(), None);
        folder.views().set(moved.path.as_str(), view);
        // Snapshots named after the old file were left behind, or a block
        // whose paths were rewritten has a new id: make them again when the
        // report keeps them (or had them, as a block save does).
        let had_snapshots = !Report::parse(&opened.text).snapshots.regions.is_empty();
        let stale = !moved.snapshots_removed.is_empty() || moved.blocks_changed;
        let mut revision = moved.revision.token();
        let mut notes: Vec<String> = moved.skipped.clone();
        if stale && (had_snapshots || wants_snapshots(&opened.text, prefs.mode.as_deref())) {
            let mut saved = Saved::default();
            match embed_blocks(&folder, &engines, &moved.path, None, prefs.images, &mut saved) {
                Ok(_) => {
                    if let Some(new) = saved.revision {
                        revision = new.token();
                    }
                }
                Err(why) => notes.push(format!(
                    "the snapshots weren't made again: {why}; refresh them (R)"
                )),
            }
        }
        Ok(no_store_json(json!({
            "path": moved.path.to_string(),
            "revision": revision,
            "snapshotsRemoved": moved.snapshots_removed.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "rewritten": moved.rewritten,
            "note": (!notes.is_empty()).then(|| notes.join("; ")),
        })))
    })
    .await;
    let ok = answer.is_ok();
    announce(&moved_from, ok).await;
    announce(&moved_to, ok).await;
    answer
}

// ---- folders ----------------------------------------------------------------

/// Folders under the root a report may go in: `""` (the root) first, then
/// every folder not hidden and not build output, sorted, depth-limited.
async fn folders(State(state): State<AppState>) -> ApiResult {
    let folder = open_folder(&state)?;
    blocking(move || {
        let vault = folder.report_root().vault();
        let mut out = vec![String::new()];
        let mut queue = vec![(VaultPath::root(), 0usize)];
        while let Some((dir, depth)) = queue.pop() {
            if depth >= FOLDER_DEPTH || out.len() >= FOLDER_LIMIT {
                continue;
            }
            let Ok(entries) = vault.list_dir(&dir, Some(FOLDER_LIMIT)) else {
                continue;
            };
            for entry in entries.iter().filter(|e| {
                e.is_dir() && !e.name().starts_with('.') && !SKIPPED_FOLDERS.contains(&e.name())
            }) {
                if let Ok(child) = dir.child(entry.name()) {
                    out.push(child.to_string());
                    queue.push((child, depth + 1));
                }
            }
        }
        out.sort();
        out.truncate(FOLDER_LIMIT);
        Ok(no_store_json(json!({ "folders": out })))
    })
    .await
}

// ---- the builder's books ------------------------------------------------------

/// What the guided builder offers for the report at `path` (or the
/// folder's main books): accounts (a tree, typed), commodities by use, the
/// books' tags for pivots, and one block per tracker.
async fn books(State(state): State<AppState>, Query(query): Query<PathQuery>) -> ApiResult {
    let folder = open_folder(&state)?;
    let report = context(&query)?;
    blocking(move || {
        let (found, _, tags) = books_and_tags(&folder, report.as_ref());
        let root = folder.report_root();
        let journals = report
            .as_ref()
            .and_then(|path| {
                let r = root.load(path).ok()?;
                root.resolve_journals(path, &r.frontmatter).ok()
            })
            .map(|j| j.paths)
            .unwrap_or_else(|| root.main_journals());
        let merged = folder
            .inputs(&journals)
            .map(|inputs| merge(inputs.parsed().iter().map(|p| Books::read(&p.journal))))
            .unwrap_or_default();
        Ok(no_store_json(json!({
            "accounts": merged.accounts,
            "commodities": merged.commodities,
            "tags": tags,
            "trackers": tracker_blocks(&found),
        })))
    })
    .await
}

/// Several journals' books as one: accounts by name (postings summed),
/// commodities in first-seen order.
fn merge(all: impl Iterator<Item = Books>) -> Books {
    let mut accounts: BTreeMap<String, BookAccount> = BTreeMap::new();
    let mut commodities: Vec<String> = Vec::new();
    for books in all {
        for account in books.accounts {
            accounts
                .entry(account.name.clone())
                .and_modify(|a| {
                    a.postings += account.postings;
                    a.kind = a.kind.or(account.kind);
                })
                .or_insert(account);
        }
        for commodity in books.commodities {
            if !commodities.contains(&commodity) {
                commodities.push(commodity);
            }
        }
    }
    Books {
        accounts: accounts.into_values().collect(),
        commodities,
    }
}

// ---- entries ----------------------------------------------------------------

#[derive(Deserialize)]
struct EntriesBody {
    path: String,
    id: String,
}

/// The transactions behind block `id` (Expand → Show entries): `print`
/// over the block's own query and period ([`reporter_core::DataSpec::entries`],
/// validated by the same allowlist), on the report's journals, through the
/// same engine (pre-flight, limits, cache).
async fn entries(
    State(state): State<AppState>,
    payload: Result<Json<EntriesBody>, JsonRejection>,
) -> ApiResult {
    let EntriesBody { path, id } = body(payload)?;
    let folder = open_folder(&state)?;
    let path = blocks::report_path(&path)?;
    let engines = state.engines();
    blocking(move || {
        let report = blocks::load(&folder, &path)?;
        let block = report.block(&id).ok_or_else(|| {
            ApiError::status(StatusCode::NOT_FOUND, format!("{path} has no block {id}"))
        })?;
        let root = folder.report_root();
        let spec = block
            .body
            .data_spec(&root.args(&path))
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let entries = spec
            .entries()
            .ok_or_else(|| {
                ApiError::bad_request(
                    "this block is computed by Reporter; it has no hledger transactions to list",
                )
            })?
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let journals = root
            .resolve_journals(&path, &report.frontmatter)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let inputs = folder
            .inputs(&journals.paths)
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let table = engines
            .run(&entries, &inputs)
            .map_err(ApiError::bad_request)?;
        Ok(no_store_json(json!({
            "source": entries.to_source_string(),
            "command": blocks::command_line(&entries, &journals.paths),
            "grid": table.to_grid_json(),
            // What the list can't say by itself: a historical report's
            // balances include entries before its start.
            "note": spec.entries_note(),
        })))
    })
    .await
}
