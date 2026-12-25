//! What the system's own widgets (an iPhone's home screen) show, written as
//! small JSON files: a widget runs in another process, with little time and
//! memory, so it reads what the app worked out. (Not the web widget the
//! report pages load.)
//!
//! ```text
//! index.json           every report and its blocks, and which file each is in
//! trackers.json        every tracker, as its Today card shows it
//! block-<16 hex>.json  one per report block a widget can draw
//! ```
//!
//! **Days.** Everything is worked out once per day asked for, usually today
//! and tomorrow: a widget has to be right after midnight, when no app has run.
//! A day is as if nothing more were logged. All of it is as of that day: the
//! native engine's clock (`-b "last monday"`), the renderer's (streaks, pace)
//! and the cards'. The native engine answers for every block, also where
//! hledger is installed, since hledger's own clock can't be moved.
//!
//! **Failures** stay where they are: a block that can't be worked out has a
//! file that says why, in words for a phone. While a journal is still to be
//! downloaded, the files of the blocks that read it stay as they were, and so
//! do its trackers on the days they have.
//!
//! **Writes.** Each file is replaced whole (a temporary file, then a rename),
//! the index last, so what it names exists. A file whose contents are the
//! same is left alone, and so is an index with only a new time in it: its
//! `written` is when anything last changed. A block's file is named by a hash
//! of its report's path and its id, so it is the same file for as long as the
//! block's text is. Block files the index no longer names are deleted;
//! nothing else in the folder is touched.
#![cfg_attr(not(feature = "mobile"), allow(dead_code))]

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ledgeline_core::parse::ParsedJournal;
use ledgeline_core::ui_prefs::Favourite;
use ledgeline_core::vault::VaultPath;
use reporter_core::engine::{Engine, EngineError};
use reporter_core::render::{AccountHint, figure, figures};
use reporter_core::report::block_titles;
use reporter_core::track::glance::{Glance, glance};
use reporter_core::track::goals::goals;
use reporter_core::track::{Trackers, summary};
use reporter_core::{
    Block, DataSpec, Figure, Inputs, InputsError, NativeEngine, RenderContext, ThemeMode,
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::blocks::{self, NEEDS_JOURNAL};
use super::folder::OpenFolder;
use super::vault::{View, is_markdown};
use super::{prefs, track};

const VERSION: u32 = 1;
const INDEX: &str = "index.json";
const TRACKERS: &str = "trackers.json";
const BLOCK_PREFIX: &str = "block-";
const BLOCK_SUFFIX: &str = ".json";

/// The width blocks are laid out at: about a medium widget's, which decides
/// how many ticks an axis has.
const WIDTH: u32 = 360;

/// The most blocks worked out at once.
const WORKERS: usize = 4;

/// What [`write`] is asked for.
pub(crate) struct Request<'a> {
    /// The favourites, for the trackers' slots.
    pub pinned: &'a [Favourite],
    /// Files the reports read that are listed in the folder but not on the
    /// device: what was last written for a report among them, or worked out
    /// from a journal among them, is kept.
    pub away: &'a [String],
    /// The days, `YYYY-MM-DD`, today first.
    pub days: &'a [String],
    /// Now, with its offset.
    pub written: &'a str,
}

/// What [`write`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WidgetFiles {
    /// The files written or deleted, by name. Empty when nothing changed.
    pub changed: Vec<String>,
    /// How many blocks have a file.
    pub blocks: usize,
    /// How many trackers there are.
    pub trackers: usize,
}

#[derive(Serialize)]
struct Index<'a> {
    version: u32,
    written: &'a str,
    today: &'a str,
    reports: Vec<Value>,
}

#[derive(Serialize)]
struct IndexReport {
    path: String,
    title: String,
    view: View,
    blocks: Vec<IndexBlock>,
}

#[derive(Serialize)]
struct IndexBlock {
    id: String,
    ordinal: usize,
    title: String,
    /// What its first figure is, or what it is instead.
    kind: &'static str,
    /// `None` exactly when `unavailable` says why.
    file: Option<String>,
    unavailable: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BlockFile<'a> {
    version: u32,
    report: &'a str,
    report_title: &'a str,
    id: &'a str,
    title: &'a str,
    days: Vec<BlockDay>,
}

#[derive(Serialize)]
struct BlockDay {
    day: String,
    figures: Vec<Figure>,
    problem: Option<String>,
}

#[derive(Serialize)]
struct TrackersFile {
    version: u32,
    /// Why some trackers may be missing (a journal that can't be read).
    problem: Option<String>,
    days: Vec<TrackersDay>,
}

#[derive(Serialize)]
struct TrackersDay {
    day: String,
    trackers: Vec<Shown>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Shown {
    Now(Box<Glance>),
    /// As last written.
    Kept(Value),
}

impl Request<'_> {
    /// Whether a journal, or what one reads, is still to be downloaded: an
    /// error reading the books is no news then.
    fn is_waiting(&self) -> bool {
        self.away.iter().any(|path| !is_markdown(path))
    }
}

/// Work everything out for `request`'s days and write it into `out`.
/// Blocks.
///
/// # Errors
/// Why a file couldn't be written. The index still names what it did before.
pub(crate) fn write(
    folder: &OpenFolder,
    request: &Request<'_>,
    out: &Path,
) -> Result<WidgetFiles, String> {
    std::fs::create_dir_all(out).map_err(|e| failed(out, &e))?;
    let read_old = |name: &str| -> Option<Value> {
        let bytes = std::fs::read(out.join(name)).ok()?;
        serde_json::from_slice(&bytes).ok()
    };
    let old = read_old(INDEX);

    let mut index = Vec::new();
    let mut changed = Vec::new();
    let mut put = |name: &str, bytes: &[u8]| -> Result<(), String> {
        if replace(out, name, bytes)? {
            changed.push(name.to_string());
        }
        Ok(())
    };

    let (reports, _) = blocks::reports(folder);
    let read: Vec<ReadReport> = reports
        .into_iter()
        .map(|(path, report, entry)| ReadReport::new(folder, path, &report, entry))
        .collect();
    let jobs: Vec<(&ReadReport, &ReadBlock)> = read
        .iter()
        .flat_map(|report| report.blocks.iter().map(move |block| (report, block)))
        .filter(|(_, block)| block.shown.is_ok())
        .filter(|(report, block)| {
            let keeps = request.is_waiting() && report.inputs.is_err();
            !(keeps
                && out
                    .join(block_file(&report.path, &block.block.id))
                    .is_file())
        })
        .collect();
    let engines: Vec<(String, NativeEngine)> = request
        .days
        .iter()
        .map(|day| (day.clone(), NativeEngine::fixed(day.clone())))
        .collect();
    let files = in_parallel(jobs.len(), |at| {
        let (report, block) = jobs[at];
        json(&BlockFile {
            version: VERSION,
            report: &report.path,
            report_title: &report.title,
            id: &block.block.id,
            title: &block.title,
            days: engines
                .iter()
                .map(|(day, engine)| block_day(report, block, day, engine))
                .collect(),
        })
    });
    for ((report, block), file) in jobs.iter().zip(files) {
        put(&block_file(&report.path, &block.block.id), &file?)?;
    }

    let old_trackers = read_old(TRACKERS).filter(|old| old["version"] == VERSION);
    let trackers = trackers(folder, request, old_trackers.as_ref());
    let count = trackers.days.first().map_or(0, |day| day.trackers.len());
    put(TRACKERS, &json(&trackers)?)?;

    for report in &read {
        index.push(value(&report.index())?);
    }
    keep_away(&mut index, old.as_ref(), request.away);
    let named = named_files(&index);
    let index = Index {
        version: VERSION,
        written: request.written,
        today: request.days.first().map_or("", String::as_str),
        reports: index,
    };
    let same = changed.is_empty() && old.is_some_and(|old| same_but_written(&old, &index));
    if !same {
        replace(out, INDEX, &json(&index)?)?;
        changed.push(INDEX.to_string());
    }
    changed.extend(delete_stale(out, &named));
    Ok(WidgetFiles {
        changed,
        blocks: named.len(),
        trackers: count,
    })
}

// ===========================================================================
// Blocks
// ===========================================================================

/// A report with everything its blocks need that has to be read from a file,
/// so working them out reads none.
struct ReadReport {
    path: String,
    title: String,
    view: View,
    blocks: Vec<ReadBlock>,
    /// The journals, or in words why there are none.
    inputs: Result<Arc<Inputs>, String>,
    hints: Vec<AccountHint>,
}

struct ReadBlock {
    block: Block,
    title: String,
    /// The word for its figure, or for what it is instead and why it has none.
    shown: Result<&'static str, (&'static str, &'static str)>,
    /// What it asks for, or why that isn't valid.
    spec: Result<DataSpec, String>,
}

impl ReadReport {
    fn new(
        folder: &OpenFolder,
        path: VaultPath,
        report: &reporter_core::Report,
        entry: blocks::ReportEntry,
    ) -> Self {
        let args = folder.report_root().args(&path);
        let blocks: Vec<ReadBlock> = report
            .blocks
            .iter()
            .zip(block_titles(report))
            .map(|(block, title)| ReadBlock {
                block: block.clone(),
                title,
                shown: figure::shown_as(&block.body),
                spec: block.body.data_spec(&args).map_err(|e| e.to_string()),
            })
            .collect();
        // A report with nothing for a widget needs no journal read.
        let inputs = if blocks.iter().any(|b| b.shown.is_ok()) {
            blocks::report_inputs(folder, &path, report).map_err(|e| no_inputs(&e))
        } else {
            Err(String::new())
        };
        let hints = inputs
            .as_ref()
            .map(|inputs| inputs.account_hints().0)
            .unwrap_or_default();
        Self {
            path: entry.path,
            title: entry.title,
            view: entry.view,
            blocks,
            inputs,
            hints,
        }
    }

    fn index(&self) -> IndexReport {
        IndexReport {
            path: self.path.clone(),
            title: self.title.clone(),
            view: self.view,
            blocks: self
                .blocks
                .iter()
                .map(|b| {
                    let (kind, unavailable) = match b.shown {
                        Ok(kind) => (kind, None),
                        Err((kind, why)) => (kind, Some(why)),
                    };
                    IndexBlock {
                        id: b.block.id.clone(),
                        ordinal: b.block.ordinal,
                        title: b.title.clone(),
                        kind,
                        file: unavailable
                            .is_none()
                            .then(|| block_file(&self.path, &b.block.id)),
                        unavailable,
                    }
                })
                .collect(),
        }
    }
}

/// One block as of `day`: its figures, or why there are none.
fn block_day(report: &ReadReport, read: &ReadBlock, day: &str, engine: &NativeEngine) -> BlockDay {
    let drawn = guarded(|| {
        let inputs = report.inputs.as_ref().map_err(Clone::clone)?;
        let spec = read.spec.as_ref().map_err(Clone::clone)?;
        let table = engine
            .run(spec, inputs)
            .map_err(|e| inputs.redactor().apply(&no_table(&e)))?;
        let ctx = RenderContext {
            width: WIDTH,
            theme: ThemeMode::Snapshot,
            today: Some(day.to_string()),
            hints: report.hints.clone(),
            ..RenderContext::new(read.block.id.clone())
        };
        Ok(figures(&read.block.body, &table, &ctx))
    });
    let (figures, problem) = match drawn {
        Err(why) => (Vec::new(), Some(why)),
        Ok(all) => {
            let (figures, empty): (Vec<_>, Vec<_>) = all.into_iter().partition(Result::is_ok);
            let figures: Vec<Figure> = figures.into_iter().flatten().collect();
            // Something to draw is enough: a display with nothing is left out.
            let why = empty.into_iter().find_map(Result::err);
            let problem = if figures.is_empty() { why } else { None };
            (figures, problem)
        }
    };
    BlockDay {
        day: day.to_string(),
        figures,
        problem,
    }
}

/// Why a report's journals can't be read, for a phone.
fn no_inputs(error: &InputsError) -> String {
    match error {
        InputsError::NoJournal { .. } => NEEDS_JOURNAL.to_string(),
        InputsError::BadEntry { why, .. } => {
            format!("This report's journal can't be used: {why}.")
        }
        other => other.without_hledger(),
    }
}

/// Why a block has no table, for a phone.
fn no_table(error: &EngineError) -> String {
    match error {
        EngineError::NeedsHledger { reason, .. } => {
            format!("A widget can't show this yet: only hledger can work it out ({reason}).")
        }
        EngineError::TooManyCells { .. } => "This has too many numbers to show. Give it a shorter \
                                             period, longer steps or fewer accounts."
            .to_string(),
        other => other.to_string(),
    }
}

/// `work`, with a panic in it an error like any other.
fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("This couldn't be worked out.".to_string()))
}

/// `work(0)` … `work(count - 1)`, a few at a time, in order.
fn in_parallel<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(WORKERS)
        .min(count);
    if workers < 2 {
        return (0..count).map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let take = || {
        std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)))
            .take_while(|at| *at < count)
            .map(|at| (at, work(at)))
            .collect::<Vec<_>>()
    };
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(take)).collect();
        handles
            .into_iter()
            .flat_map(|h| {
                h.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

// ===========================================================================
// Trackers
// ===========================================================================

/// Every tracker of the folder's Track journals on each day; those of a
/// journal still to be downloaded as `old` has them.
fn trackers(folder: &OpenFolder, request: &Request<'_>, old: Option<&Value>) -> TrackersFile {
    let days: Vec<&str> = request.days.iter().map(String::as_str).collect();
    let mut found: Vec<Vec<Shown>> = days.iter().map(|_| Vec::new()).collect();
    let mut problems = Vec::new();
    let journals = match track::track_journals(folder) {
        Ok(journals) => journals,
        Err(_) if folder.report_root().standalone_journals().is_empty() => {
            problems.push("There is no journal in this folder yet.".to_string());
            Vec::new()
        }
        Err(error) => {
            problems.push(error.into_message());
            Vec::new()
        }
    };
    for path in &journals {
        let read = guarded(|| with_parsed(folder, path, |parsed| glances(path, parsed, &days)));
        match read {
            Ok(read) => {
                for (day, list) in found.iter_mut().zip(read) {
                    day.extend(list.into_iter().map(|glance| Shown::Now(Box::new(glance))));
                }
            }
            Err(why) => {
                problems.push(why);
                if let Some(old) = old.filter(|_| request.is_waiting()) {
                    for (on, day) in found.iter_mut().zip(&days) {
                        on.extend(kept(old, path, day).cloned().map(Shown::Kept));
                    }
                }
            }
        }
    }
    let places = track::Places::new(&journals);
    for day in &mut found {
        tell_apart(day, &places, request.pinned);
    }
    TrackersFile {
        version: VERSION,
        problem: (!problems.is_empty()).then(|| problems.join(" ")),
        days: days
            .into_iter()
            .zip(found)
            .map(|(day, trackers)| TrackersDay {
                day: day.to_string(),
                trackers,
            })
            .collect(),
    }
}

/// `journal`'s trackers on `day` in the trackers file `old`.
fn kept<'a>(old: &'a Value, journal: &VaultPath, day: &str) -> impl Iterator<Item = &'a Value> {
    let on = old["days"]
        .as_array()
        .and_then(|days| days.iter().find(|on| on["day"] == day))
        .and_then(|on| on["trackers"].as_array());
    on.into_iter()
        .flatten()
        .filter(move |tracker| tracker["journal"] == journal.as_str())
}

/// Which journal a tracker is in, where another has the same account, and the
/// favourite slot of each that is pinned. Those kept from before have both.
fn tell_apart(day: &mut [Shown], places: &track::Places, pinned: &[Favourite]) {
    let mut now: Vec<&mut Glance> = day
        .iter_mut()
        .filter_map(|shown| match shown {
            Shown::Now(glance) => Some(&mut **glance),
            Shown::Kept(_) => None,
        })
        .collect();
    let accounts: Vec<String> = now.iter().map(|g| g.account.clone()).collect();
    for glance in &mut now {
        if accounts.iter().filter(|a| **a == glance.account).count() > 1 {
            glance.place = places.of(&glance.journal).map(str::to_string);
        }
    }
    for (at, favourite) in pinned.iter().take(prefs::PINNED_SLOTS).enumerate() {
        if favourite.template.is_some() || favourite.from.is_some() {
            continue;
        }
        let same: Vec<(usize, String)> = now
            .iter()
            .enumerate()
            .filter(|(_, g)| g.account == favourite.account)
            .map(|(i, g)| (i, g.journal.clone()))
            .collect();
        if let Some((i, _)) =
            track::favourites_own(favourite, places, &same, |(_, journal)| journal)
        {
            now[*i].pinned.get_or_insert(at + 1);
        }
    }
}

/// One journal's trackers on each day, in the Today cards' order.
fn glances(path: &VaultPath, parsed: &ParsedJournal, days: &[&str]) -> Vec<Vec<Glance>> {
    let journal = &parsed.journal;
    let mut found: Vec<Vec<Glance>> = days.iter().map(|_| Vec::new()).collect();
    for tracker in &Trackers::read(journal).list {
        let cards = summary::cards(journal, tracker, &goals(journal, tracker), days);
        for (day, card) in found.iter_mut().zip(cards) {
            day.extend(card.map(|card| glance(path.as_str(), journal, tracker, &card)));
        }
    }
    found
}

/// `read` over `journal`, parsed already when a report reads it too.
///
/// # Errors
/// Why it can't be read.
fn with_parsed<T>(
    folder: &OpenFolder,
    journal: &VaultPath,
    read: impl FnOnce(&ParsedJournal) -> T,
) -> Result<T, String> {
    let preflighted = match folder.preflighted(journal) {
        Some(found) => Ok(found),
        None => folder
            .inputs(std::slice::from_ref(journal))
            .map(|inputs| (inputs, 0)),
    };
    match preflighted {
        Ok((inputs, at)) => inputs
            .parsed()
            .get(at)
            .map(read)
            .ok_or_else(|| format!("{journal} couldn't be read")),
        // Some books are fine for Track and not for a report (an include that
        // can't be read).
        Err(refused) => track::parse_books(&*track::books_vault(folder), journal)
            .map(|parsed| read(&parsed))
            .map_err(|_| refused.without_hledger()),
    }
}

// ===========================================================================
// Files
// ===========================================================================

/// The name of the file block `id` of the report at `path` is in.
fn block_file(path: &str, id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(path.as_bytes());
    hash.update([0]);
    hash.update(id.as_bytes());
    let name: String = hash.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{BLOCK_PREFIX}{name}{BLOCK_SUFFIX}")
}

/// Whether `name` is one [`block_file`] makes.
fn is_block_file(name: &str) -> bool {
    name.strip_prefix(BLOCK_PREFIX)
        .and_then(|rest| rest.strip_suffix(BLOCK_SUFFIX))
        .is_some_and(|hex| {
            hex.len() == 16
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

/// Carry over `old`'s entries for the reports that are `away`: they come
/// back with the same blocks, and a widget showing one shouldn't lose it.
fn keep_away(index: &mut Vec<Value>, old: Option<&Value>, away: &[String]) {
    let path = |report: &Value| report["path"].as_str().unwrap_or_default().to_string();
    let here: BTreeSet<String> = index.iter().map(path).collect();
    let kept = old
        .filter(|old| old["version"] == VERSION)
        .and_then(|old| old["reports"].as_array())
        .into_iter()
        .flatten()
        .filter(|report| {
            let path = path(report);
            away.contains(&path) && !here.contains(&path)
        });
    index.extend(kept.cloned());
    index.sort_by_key(path);
}

/// The block files `reports` name.
fn named_files(reports: &[Value]) -> BTreeSet<String> {
    reports
        .iter()
        .filter_map(|report| report["blocks"].as_array())
        .flatten()
        .filter_map(|block| block["file"].as_str())
        .map(str::to_string)
        .collect()
}

/// Whether `old` is `index` but for its time.
fn same_but_written(old: &Value, index: &Index<'_>) -> bool {
    old["version"] == index.version
        && old["today"] == index.today
        && old["reports"]
            .as_array()
            .is_some_and(|reports| *reports == index.reports)
}

/// Write `bytes` as `name` in `dir`, whole or not at all. `false` when the
/// file held them already.
///
/// Not synced to disk: the app can write all of this again at any time, and
/// compares contents before it leaves a file alone.
fn replace(dir: &Path, name: &str, bytes: &[u8]) -> Result<bool, String> {
    let path = dir.join(name);
    if std::fs::read(&path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    let temporary = dir.join(format!(".{name}.tmp"));
    std::fs::write(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, &path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            failed(&path, &e)
        })?;
    Ok(true)
}

/// Delete the block files in `dir` that aren't `named`; the ones that went.
/// One that can't be deleted does no harm and is tried again next time.
fn delete_stale(dir: &Path, named: &BTreeSet<String>) -> Vec<String> {
    let mut stale: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_block_file(name) && !named.contains(name))
        .filter(|name| std::fs::remove_file(dir.join(name)).is_ok())
        .collect();
    stale.sort();
    stale
}

fn json(value: &impl Serialize) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|e| format!("a widget file: {e}"))
}

fn value(value: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| format!("a widget file: {e}"))
}

/// A file problem by the file's name: its whole path says nothing to anyone.
fn failed(path: &Path, error: &std::io::Error) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    format!("{}: {error}", name.to_string_lossy())
}

#[cfg(test)]
mod tests;
