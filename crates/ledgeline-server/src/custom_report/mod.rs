//! Reports → Custom: one block of a report made in Ledgeline Reporter.
//!
//! | Route                              | Does |
//! |------------------------------------|------|
//! | `GET /api/custom-report?width=`    | The chosen block, drawn, or why there is none to show. |
//! | `GET /api/custom-report/reports`   | The reports in the books' folder, each with an id. |
//! | `POST /api/custom-report/browse`   | The desktop: the file picker, for a report anywhere. |
//! | `POST /api/custom-report/blocks`   | `{report}`: that report's blocks, by title. |
//! | `POST /api/custom-report/preview`  | `{report, index, width}`: one of them, drawn. |
//! | `POST /api/custom-report/choose`   | `{report, index}`: show that one from now on. |
//! | `POST /api/custom-report/open`     | The desktop: open Reporter at the chosen report. |
//!
//! # Which files are read
//!
//! A request never names a file. The reports it can ask for are the ones this
//! server found under the books' folder or the user picked in the system's
//! file picker; each has a random id, good for the books it was issued for, and
//! an id is all the page sends. Bodies with any other field are refused. The
//! choice itself is written by this server alone ([`choice`]).
//!
//! # What runs
//!
//! `reporter-core` reads the report under Reporter's own limits (file sizes,
//! the allowlist of commands, the guards on journals and includes, the
//! template sandbox) and computes the block itself. This crate doesn't have its
//! `hledger` engine, so nothing is started: the few hledger queries it doesn't
//! compute are answered with a sentence that sends the user to Reporter.

mod choice;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::response::Response;
use ledgeline_core::vault::{Vault, VaultPath};
use reporter_core::engine::{Engine as _, EngineError};
use reporter_core::root::find_root;
use reporter_core::show::{self, BlockResult, Selector, Show, Sizes};
use reporter_core::{NativeEngine, Report, ReportRoot};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::edit_api::json_body;
use crate::error::AppError;
use crate::new_ledger_api::one_time_id;
use crate::reports_api::compute;
use crate::security::no_store_json;
use crate::ui_prefs;
use choice::Choice;

/// The most reports listed.
const MAX_LISTED: usize = 500;

/// A report file: one of the books' folder's, or one the user picked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// In the books' vault.
    Books(VaultPath),
    /// Elsewhere on this computer (canonical).
    Elsewhere(PathBuf),
}

/// A report the page may ask for.
#[derive(Debug)]
struct Offered {
    id: String,
    /// The books it was offered for ([`ui_prefs::ledger_id`]).
    books: String,
    place: Place,
}

/// The Custom tab's session state.
#[derive(Debug, Default)]
pub(crate) struct CustomReports {
    offered: Mutex<Vec<Offered>>,
    kept: choice::Kept,
}

impl CustomReports {
    /// The id for `place` in `books`: the one it has, or a new one.
    fn offer(&self, books: &str, place: Place) -> Result<String, AppError> {
        let mut offered = self.offered.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = offered
            .iter()
            .find(|o| o.books == books && o.place == place)
        {
            return Ok(known.id.clone());
        }
        let id = one_time_id()?;
        offered.push(Offered {
            id: id.clone(),
            books: books.to_string(),
            place,
        });
        Ok(id)
    }

    fn find(&self, books: &str, id: &str) -> Option<Place> {
        self.offered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|o| o.id == id && o.books == books)
            .map(|o| o.place.clone())
    }
}

/// A report file and the folder it is read in.
struct Located {
    root: ReportRoot,
    path: VaultPath,
    /// What the user knows it by: its path from the books' folder, or from
    /// the home folder.
    file: String,
    /// What to hand Reporter: the books, or the report's own folder.
    open_on: Option<PathBuf>,
}

impl Located {
    fn of(state: &AppState, place: &Place) -> Result<Self, AppError> {
        let located = match place {
            Place::Books(path) => {
                let location = state.snapshot().storage().ok_or_else(no_books)?;
                Self {
                    root: ReportRoot::shared(Arc::clone(location.vault())),
                    path: path.clone(),
                    file: path.to_string(),
                    open_on: location.vault().local_path(location.main()),
                }
            }
            Place::Elsewhere(file) => {
                let root = find_root(file.parent().unwrap_or(file));
                let path = VaultPath::from_absolute(&root, file)
                    .map_err(|_| AppError::NotFound(missing(&home_relative(file))))?;
                Self {
                    root: ReportRoot::local(&root),
                    path,
                    file: home_relative(file),
                    open_on: Some(root),
                }
            }
        };
        located
            .root
            .set_receivable_matching(ledgeline_core::ui_prefs::receivable_matching(
                ui_prefs::current(state).prefs(),
            ));
        Ok(located)
    }

    fn load(&self) -> Result<Report, String> {
        show::load(&self.root, &self.path).map_err(|error| error.to_string())
    }
}

fn no_books() -> AppError {
    AppError::Conflict("open a journal first".to_string())
}

fn missing(file: &str) -> String {
    format!("{file} isn't there any more.")
}

/// `file` with the home folder as `~`.
fn home_relative(file: &Path) -> String {
    let below = std::env::home_dir()
        .filter(|home| !home.as_os_str().is_empty())
        .and_then(|home| file.strip_prefix(home).ok().map(Path::to_path_buf));
    match below {
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => file.display().to_string(),
    }
}

/// Today on this computer: what a report's periods count from in Reporter.
fn local_today() -> String {
    chrono::Local::now().date_naive().to_string()
}

// ===========================================================================
// Wire types
// ===========================================================================

/// A block as the page shows it: Reporter's own drawing, and its table for
/// the export.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireBlock {
    title: String,
    svg: Option<String>,
    html: Option<String>,
    html_first: bool,
    alt: String,
    grid: Option<serde_json::Value>,
    warnings: Vec<String>,
    notes: Vec<String>,
    /// Why it can't be drawn.
    problem: Option<WireProblem>,
}

/// Why there is no chart, and what kind of thing to offer.
#[derive(Debug, Clone, Serialize)]
struct WireProblem {
    kind: Problem,
    message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Problem {
    /// The report file is gone, or isn't a report any more.
    Missing,
    /// The block chosen isn't in it any more.
    Changed,
    /// The report names no journal, and none can be chosen for it.
    NoJournal,
    /// Only hledger can answer it, which Ledgeline doesn't run for a report.
    NeedsReporter,
    /// Its command, its options or its journal has something wrong.
    Failed,
}

/// `GET /api/custom-report`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireCustomReport {
    /// Whether there is a file picker to browse with (the desktop app).
    can_browse: bool,
    /// Whether Reporter can be opened from here (the desktop app).
    can_open: bool,
    shown: Option<WireShown>,
}

/// The block chosen.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireShown {
    /// The report's title.
    report: String,
    file: String,
    title: String,
    /// The journals it reads, when they aren't the open one.
    journals: Option<Vec<String>>,
    /// Files it reads from outside its folder, as Reporter says it.
    notice: Option<String>,
    problem: Option<WireProblem>,
    block: Option<WireBlock>,
}

/// A report to choose from.
#[derive(Debug, Serialize)]
struct WireReport {
    id: String,
    title: String,
    file: String,
}

#[derive(Debug, Serialize)]
struct WireReports {
    reports: Vec<WireReport>,
    /// The folder is too big to look through all of it.
    truncated: bool,
}

/// `POST /api/custom-report/browse`: the picked report, or `null`.
#[derive(Debug, Serialize)]
struct WireBrowsed {
    report: Option<WireReport>,
}

#[derive(Debug, Serialize)]
struct WireChoices {
    title: String,
    blocks: Vec<WireChoiceBlock>,
}

#[derive(Debug, Serialize)]
struct WireChoiceBlock {
    index: usize,
    title: String,
}

/// `POST /api/custom-report/choose`.
#[derive(Debug, Serialize)]
struct WireChosen {
    /// Why the choice lasts only until Ledgeline quits, when it does.
    kept: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ShownQuery {
    width: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BlocksBody {
    report: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BlockBody {
    report: String,
    index: usize,
    width: Option<u32>,
}

// ===========================================================================
// Drawing
// ===========================================================================

/// Block `index` of `report`, drawn `width` px wide.
fn draw(
    located: &Located,
    report: &Report,
    index: usize,
    width: Option<u32>,
) -> Result<(WireBlock, Option<String>), AppError> {
    let engine = NativeEngine::new(local_today);
    let needs_reporter = AtomicBool::new(false);
    let rendered = Show {
        root: &located.root,
        path: &located.path,
        report,
        run: &|spec, inputs| {
            engine.run(spec, inputs).map_err(|error| match error {
                EngineError::NeedsHledger { reason, .. } => {
                    needs_reporter.store(true, Ordering::Relaxed);
                    format!("Only hledger can work this one out ({reason}), and Ledgeline doesn't run it for a report. Ledgeline Reporter can show it.")
                }
                other => other.to_string(),
            })
        },
        today: &local_today(),
        width,
        sizes: &Sizes::default(),
    }
    .draw(&Selector::Ordinal(index), || {
        let journals = located
            .root
            .resolve_journals(&located.path, &report.frontmatter)?;
        located.root.preflight(&journals.paths).map(Arc::new)
    })
    .map_err(|missing| AppError::NotFound(missing.to_string()))?;
    let notice = rendered.notice;
    let block = rendered
        .blocks
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Internal("the report drew no block".to_string()))?;
    Ok((
        wire_block(block, needs_reporter.into_inner(), &rendered.problems),
        notice,
    ))
}

fn wire_block(block: BlockResult, needs_reporter: bool, hints: &[String]) -> WireBlock {
    let problem = block.error.map(|message| WireProblem {
        kind: match block.needs {
            Some(_) => Problem::NoJournal,
            None if needs_reporter => Problem::NeedsReporter,
            None => Problem::Failed,
        },
        message,
    });
    // Without a block's own problem, what is wrong with the account hints.
    let hints = if problem.is_none() { hints } else { &[] };
    WireBlock {
        title: block.title,
        svg: block.svg,
        html: block.html,
        html_first: block.html_first,
        alt: block.alt,
        grid: block.grid,
        warnings: block
            .warnings
            .into_iter()
            .chain(hints.iter().cloned())
            .collect(),
        notes: block.notes,
        problem,
    }
}

/// Where the block chosen is in `report` now: by its id, else (its text was
/// edited) by its title, else at its place when the report still has as many
/// blocks as it had. `None` when it can't be told from the others.
fn find_block(report: &Report, titles: &[String], choice: &Choice) -> Option<usize> {
    let by_id = report.blocks.iter().position(|b| b.id == choice.block);
    let by_title = || titles.iter().position(|title| *title == choice.title);
    let in_place =
        || (report.blocks.len() == choice.of && choice.index < choice.of).then_some(choice.index);
    by_id.or_else(by_title).or_else(in_place)
}

/// The journals `report` reads when the open books aren't what it reads: its
/// own, as it names them.
fn other_journals(state: &AppState, located: &Located, report: &Report) -> Option<Vec<String>> {
    let journals = located
        .root
        .resolve_journals(&located.path, &report.frontmatter)
        .ok()?
        .paths;
    let real = |vault: &dyn Vault, path: &VaultPath| {
        let key = vault.key(path);
        key.canonicalize().unwrap_or(key)
    };
    let open = state
        .snapshot()
        .storage()
        .map(|location| real(location.vault().as_ref(), location.main()))?;
    let reads_open = journals
        .iter()
        .any(|journal| real(located.root.vault(), journal) == open);
    (!reads_open).then(|| journals.iter().map(ToString::to_string).collect())
}

/// The block chosen for the open books, drawn.
fn shown(state: &AppState, width: Option<u32>) -> Option<WireShown> {
    let choice = choice::current(state)?;
    let broken = |kind: Problem, message: String, report: Option<&str>| WireShown {
        report: report.unwrap_or(&choice.file).to_string(),
        file: choice.file.clone(),
        title: choice.title.clone(),
        journals: None,
        notice: None,
        problem: Some(WireProblem { kind, message }),
        block: None,
    };
    let gone = |message: String| Some(broken(Problem::Missing, message, None));
    let Some(place) = place_of(&choice.file) else {
        return gone(missing(&choice.file));
    };
    let located = match Located::of(state, &place) {
        Ok(located) => located,
        Err(error) => return gone(error.to_string()),
    };
    let report = match located.load() {
        Ok(report) => report,
        Err(_) if !located.root.vault().is_file(&located.path) => {
            return gone(missing(&located.file));
        }
        Err(message) => return gone(message),
    };
    let name = show::title_of(&located.path, &report);
    let titles = reporter_core::report::block_titles(&report);
    let Some(index) = find_block(&report, &titles, &choice) else {
        return Some(broken(
            Problem::Changed,
            "That chart has changed. Choose it again.".to_string(),
            Some(&name),
        ));
    };
    let (block, notice) = match draw(&located, &report, index, width) {
        Ok(drawn) => drawn,
        Err(error) => return Some(broken(Problem::Failed, error.to_string(), Some(&name))),
    };
    Some(WireShown {
        report: name,
        file: located.file.clone(),
        title: block.title.clone(),
        journals: other_journals(state, &located, &report),
        notice,
        problem: block.problem.clone(),
        block: Some(block),
    })
}

/// The report a saved choice names.
fn place_of(file: &str) -> Option<Place> {
    let path = Path::new(file);
    if path.is_absolute() {
        return show::is_markdown(file).then(|| Place::Elsewhere(path.to_path_buf()));
    }
    show::report_path(file).ok().map(Place::Books)
}

// ===========================================================================
// Handlers
// ===========================================================================

/// `GET /api/custom-report`.
pub(crate) async fn status(
    State(state): State<AppState>,
    Query(query): Query<ShownQuery>,
) -> Result<Response, AppError> {
    let host = state.desktop().map(|desktop| Arc::clone(desktop.host()));
    let can_open = host.as_ref().is_some_and(|host| host.can_open_reporter());
    let can_browse = host.is_some();
    let Json(answer) = compute(move || {
        Ok(WireCustomReport {
            can_browse,
            can_open,
            shown: shown(&state, query.width),
        })
    })
    .await?;
    Ok(no_store_json(answer))
}

/// `GET /api/custom-report/reports`.
pub(crate) async fn reports(State(state): State<AppState>) -> Result<Response, AppError> {
    let Json(answer) = compute(move || {
        let books = ui_prefs::ledger_id(&state).ok_or_else(no_books)?;
        let location = state.snapshot().storage().ok_or_else(no_books)?;
        let root = ReportRoot::shared(Arc::clone(location.vault()));
        let (found, truncated) = show::reports(&root);
        let reports = found
            .iter()
            .take(MAX_LISTED)
            .map(|(path, report)| {
                Ok(WireReport {
                    id: state
                        .custom_report()
                        .offer(&books, Place::Books(path.clone()))?,
                    title: show::title_of(path, report),
                    file: path.to_string(),
                })
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        Ok(WireReports {
            truncated: truncated || found.len() > MAX_LISTED,
            reports,
        })
    })
    .await?;
    Ok(no_store_json(answer))
}

/// `POST /api/custom-report/browse`.
pub(crate) async fn browse(State(state): State<AppState>) -> Result<Response, AppError> {
    let host = state
        .desktop()
        .map(|desktop| Arc::clone(desktop.host()))
        .ok_or_else(|| needs_desktop("choosing a report elsewhere"))?;
    let books = ui_prefs::ledger_id(&state).ok_or_else(no_books)?;
    let location = state.snapshot().storage().ok_or_else(no_books)?;
    let start = location.vault().local_path(&location.root_dir());
    // Not a report slot: the picker waits on a person.
    let picked = tokio::task::spawn_blocking(move || host.pick_report(start.as_deref()))
        .await
        .map_err(|error| AppError::Internal(format!("the file picker failed: {error}")))?;
    let Some(file) = picked else {
        return Ok(no_store_json(WireBrowsed { report: None }));
    };
    let Json(report) = compute(move || {
        let file = file.canonicalize().unwrap_or(file);
        // One of the books' own reports is read as one of those.
        let place = match location.vault().vault_path(&file) {
            Ok(path) if !path.is_outside() => Place::Books(path),
            _ => Place::Elsewhere(file),
        };
        let located = Located::of(&state, &place)?;
        let not_a_report = || {
            AppError::BadRequest(format!(
                "{} isn't a report. A report is a markdown file made in Ledgeline Reporter.",
                located.file
            ))
        };
        if !show::is_markdown(located.path.as_str()) {
            return Err(not_a_report());
        }
        let report = located.load().map_err(|_| not_a_report())?;
        Ok(WireReport {
            id: state.custom_report().offer(&books, place)?,
            title: show::title_of(&located.path, &report),
            file: located.file,
        })
    })
    .await?;
    Ok(no_store_json(WireBrowsed {
        report: Some(report),
    }))
}

/// The report `id` stands for, read.
fn offered(state: &AppState, id: &str) -> Result<(Place, Located, Report), AppError> {
    let place = ui_prefs::ledger_id(state)
        .and_then(|books| state.custom_report().find(&books, id))
        .ok_or_else(|| {
            AppError::NotFound("That report isn't in the list any more. Look again.".to_string())
        })?;
    let located = Located::of(state, &place)?;
    let report = located.load().map_err(AppError::NotFound)?;
    Ok((place, located, report))
}

/// `POST /api/custom-report/blocks`.
pub(crate) async fn blocks(
    State(state): State<AppState>,
    payload: Result<Json<BlocksBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let body = json_body(payload)?;
    let Json(answer) = compute(move || {
        let (_, located, report) = offered(&state, &body.report)?;
        Ok(WireChoices {
            title: show::title_of(&located.path, &report),
            blocks: reporter_core::report::block_titles(&report)
                .into_iter()
                .enumerate()
                .map(|(index, title)| WireChoiceBlock { index, title })
                .collect(),
        })
    })
    .await?;
    Ok(no_store_json(answer))
}

/// `POST /api/custom-report/preview`.
pub(crate) async fn preview(
    State(state): State<AppState>,
    payload: Result<Json<BlockBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let body = json_body(payload)?;
    let Json(block) = compute(move || {
        let (_, located, report) = offered(&state, &body.report)?;
        draw(&located, &report, body.index, body.width).map(|(block, _)| block)
    })
    .await?;
    Ok(no_store_json(block))
}

/// `POST /api/custom-report/choose`.
pub(crate) async fn choose(
    State(state): State<AppState>,
    payload: Result<Json<BlockBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let body = json_body(payload)?;
    let Json(answer) = compute(move || {
        let (place, _, report) = offered(&state, &body.report)?;
        let titles = reporter_core::report::block_titles(&report);
        let block = report
            .blocks
            .get(body.index)
            .ok_or_else(|| AppError::NotFound("That chart isn't in the report.".to_string()))?;
        let choice = Choice {
            file: match &place {
                Place::Books(path) => path.to_string(),
                Place::Elsewhere(file) => file
                    .to_str()
                    .ok_or_else(|| {
                        AppError::BadRequest("that file's path isn't plain text".to_string())
                    })?
                    .to_string(),
            },
            block: block.id.clone(),
            index: body.index,
            of: report.blocks.len(),
            title: titles.get(body.index).cloned().unwrap_or_default(),
        };
        Ok(WireChosen {
            kept: choice::save(&state, &choice)?,
        })
    })
    .await?;
    Ok(no_store_json(answer))
}

/// `POST /api/custom-report/open`.
pub(crate) async fn open(State(state): State<AppState>) -> Result<Response, AppError> {
    let host = state
        .desktop()
        .map(|desktop| Arc::clone(desktop.host()))
        .filter(|host| host.can_open_reporter())
        .ok_or_else(|| needs_desktop("opening Ledgeline Reporter"))?;
    let place = choice::current(&state)
        .and_then(|choice| place_of(&choice.file))
        .ok_or_else(|| AppError::Conflict("no report is chosen".to_string()))?;
    let located = Located::of(&state, &place)?;
    let books = located.open_on.ok_or_else(|| {
        AppError::BadRequest("these books aren't on this computer's disk".to_string())
    })?;
    let report = located.root.vault().local_path(&located.path);
    // Its own blocking thread: `open` waits for Launch Services' hand-off.
    tokio::task::spawn_blocking(move || host.open_reporter(&books, report.as_deref()))
        .await
        .map_err(|error| AppError::Internal(format!("opening Ledgeline Reporter failed: {error}")))?
        .map_err(AppError::Internal)?;
    Ok(no_store_json(serde_json::json!({ "done": true })))
}

fn needs_desktop(what: &str) -> AppError {
    AppError::EditingDisabled(format!("{what} needs the Ledgeline desktop app"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(blocks: &[&str]) -> Report {
        Report::parse(&format!(
            "---\ntype: report\n---\n{}",
            blocks
                .iter()
                .map(|body| format!("\n```ledgeline-report\n{body}\n```\n"))
                .collect::<String>()
        ))
    }

    fn found(now: &[&str], choice: &Choice) -> Option<usize> {
        let report = report(now);
        find_block(
            &report,
            &reporter_core::report::block_titles(&report),
            choice,
        )
    }

    #[test]
    fn an_edited_block_is_found_again_and_another_never_stands_in() {
        const RENT: &str = "bal rent -M\n\nLine title=\"Rent\"";
        const FOOD: &str = "bal food -M\n\nLine title=\"Food\"";
        let chosen = report(&[RENT, FOOD]);
        let choice = Choice {
            file: "r.md".to_string(),
            block: chosen.blocks[1].id.clone(),
            index: 1,
            of: 2,
            title: "Food".to_string(),
        };
        // Moved, its text the same: by its id.
        assert_eq!(found(&[FOOD, RENT], &choice), Some(0));
        // Edited and moved: by its title.
        let edited = "bal food -W\n\nLine title=\"Food\"";
        assert_eq!(found(&[RENT, RENT, edited], &choice), Some(2));
        // Edited and renamed where it stood: by its place.
        let renamed = "bal food -W\n\nLine title=\"Groceries\"";
        assert_eq!(found(&[RENT, renamed], &choice), Some(1));
        // Gone: its neighbours are not it.
        assert_eq!(found(&[RENT], &choice), None);
        assert_eq!(found(&[RENT, RENT, renamed], &choice), None);
    }
}
