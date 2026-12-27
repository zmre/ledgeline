//! What the API answers about reports: the folder's list, one report's
//! blocks, and blocks rendered.
//!
//! A render reads the report fresh, resolves and pre-flights its journals
//! (cached by the folder until the watcher sees a change), validates each
//! block through the allowlist (the only way to hledger), runs it
//! (hledger's results cached by argv and every source's fingerprint;
//! Reporter's own commands computed natively), and draws it with the live
//! theme's colours and the journals' account hints. Each result carries a
//! `generation`, a hash of what it shows, so the widget swaps only the
//! blocks that changed: after an edit to one journal, only the blocks that
//! read it re-run hledger, and only those whose output moved are redrawn.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use ledgeline_core::vault::VaultPath;
use reporter_core::engine::{Engine, EngineError};
#[cfg(feature = "hledger")]
use reporter_core::engine::{HledgerEngine, run_found};
use reporter_core::{
    Block, DataSpec, DataTable, Inputs, InputsError, NativeEngine, RenderContext, Report,
    ThemeMode, render_block,
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::folder::OpenFolder;
use super::vault::{View, is_markdown};
#[cfg(any(feature = "hledger", feature = "ai"))]
pub(crate) use crate::session::candidates;
pub(crate) use crate::session::local_today;
use crate::session::outside_notice;

/// The narrowest and widest a block is laid out at.
pub(super) const WIDTH_RANGE: (u32, u32) = (240, 2400);

/// Why a report the native engine refuses has no table, where hledger can't
/// run at all.
#[cfg(not(feature = "hledger"))]
fn on_this_device(error: EngineError) -> String {
    match error {
        EngineError::NeedsHledger { command, reason } => format!(
            "`{command}` can't be shown on this device yet: {reason}. Ledgeline Reporter on a \
             computer can show it."
        ),
        other => other.to_string(),
    }
}

/// The engines every folder shares: hledger found once (the `hledger`
/// feature), and the native one as of the local date.
#[derive(Debug)]
pub(crate) struct Engines {
    #[cfg(feature = "hledger")]
    hledger: OnceLock<Result<HledgerEngine, EngineError>>,
    native: NativeEngine,
}

impl Default for Engines {
    fn default() -> Self {
        Self {
            #[cfg(feature = "hledger")]
            hledger: OnceLock::new(),
            native: NativeEngine::new(local_today),
        }
    }
}

impl Engines {
    /// Run one validated block. MERGE SEAM (assistant): `pub(crate)` for
    /// the assistant's `run_source`.
    pub(crate) fn run(&self, spec: &DataSpec, inputs: &Inputs) -> Result<DataTable, String> {
        match spec {
            DataSpec::Native(_) => self.native.run(spec, inputs).map_err(|e| e.to_string()),
            #[cfg(not(feature = "hledger"))]
            DataSpec::Hledger(_) => self.native.run(spec, inputs).map_err(on_this_device),
            #[cfg(feature = "hledger")]
            DataSpec::Hledger(_) => {
                let engine = self
                    .hledger
                    .get_or_init(|| HledgerEngine::resolve(candidates()))
                    .as_ref();
                let table = run_found(engine, &self.native, spec, inputs);
                crate::shadow::compare(engine, spec, inputs);
                table
            }
        }
    }
}

/// A report in the folder's list.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ReportEntry {
    pub path: String,
    pub title: String,
    /// Its page on this server (MBR's URL for the file).
    pub url: String,
    /// The view it shows in now.
    pub view: View,
    /// Its folder (`""` at the root).
    pub folder: String,
}

/// `GET /api/folder`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FolderListing {
    pub open: bool,
    pub name: String,
    /// The folder, `~` for the home folder.
    pub root: String,
    pub reports: Vec<ReportEntry>,
    pub problems: Vec<String>,
}

/// Every report in the folder, read, with its place in the list, sorted by
/// path; and whether the scan stopped short.
pub(crate) fn reports(folder: &OpenFolder) -> (Vec<(VaultPath, Report, ReportEntry)>, bool) {
    let root = folder.report_root();
    let (paths, truncated) = root.report_paths();
    let mut reports: Vec<_> = paths
        .into_iter()
        .filter_map(|path| {
            let report = root.load(&path).ok()?;
            let entry = entry(folder, &path, &report);
            Some((path, report, entry))
        })
        .collect();
    reports.sort_by(|(_, _, a), (_, _, b)| a.path.cmp(&b.path));
    (reports, truncated)
}

/// The folder's reports, sorted by path.
pub(crate) fn listing(folder: &OpenFolder) -> FolderListing {
    let (reports, truncated) = reports(folder);
    let reports = reports.into_iter().map(|(_, _, entry)| entry).collect();
    FolderListing {
        open: true,
        name: folder.name(),
        root: tilde(&folder.root().display().to_string()),
        reports,
        problems: if truncated {
            vec![
                "the folder has more files than Reporter scans; some reports may be missing"
                    .to_string(),
            ]
        } else {
            Vec::new()
        },
    }
}

fn entry(folder: &OpenFolder, path: &VaultPath, report: &Report) -> ReportEntry {
    let own = View::default_of(&report.frontmatter);
    ReportEntry {
        path: path.to_string(),
        title: title_of(path, report),
        url: page_url(path.as_str()),
        view: folder.views().get(path.as_str()).unwrap_or(own),
        folder: path.parent().map(|p| p.to_string()).unwrap_or_default(),
    }
}

/// A report's title: `title:`, else its file name without `.md`.
fn title_of(path: &VaultPath, report: &Report) -> String {
    report
        .frontmatter
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            let name = path.as_str().rsplit('/').next().unwrap_or(path.as_str());
            name.rsplit_once('.')
                .map_or(name, |(stem, _)| stem)
                .to_string()
        })
}

/// The home folder as `~` in a path shown to the user.
fn tilde(path: &str) -> String {
    let below = std::env::home_dir()
        .filter(|home| !home.as_os_str().is_empty())
        .and_then(|home| Some(Path::new(path).strip_prefix(home).ok()?.to_path_buf()));
    match below {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.to_string(),
    }
}

/// MBR's URL for a markdown file: its path without the extension, each
/// segment percent-encoded, with a trailing slash; an `index.md` is its
/// folder's page.
pub(crate) fn page_url(path: &str) -> String {
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if let Some(last) = segments.pop() {
        let stem = last.rsplit_once('.').map_or(last, |(stem, _)| stem);
        if !stem.eq_ignore_ascii_case("index") {
            segments.push(stem);
        }
    }
    let mut url = String::from("/");
    for segment in segments {
        url.push_str(&percent_encode(segment));
        url.push('/');
    }
    url
}

fn percent_encode(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Why a report can't be answered for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Missing {
    /// No such report (or not markdown, or not `type: report`, or outside).
    Report(String),
    /// The report has no such block.
    Block(String),
}

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Report(m) | Self::Block(m) => f.write_str(m),
        }
    }
}

/// A report path from a request: relative, inside the folder, markdown.
pub(crate) fn report_path(raw: &str) -> Result<VaultPath, Missing> {
    // MBR writes a page's `filePath` with the OS separator, so on Windows the
    // widget sends `reports\health.md`.
    let raw = raw.replace('\\', "/");
    let raw = raw.as_str();
    let path = VaultPath::new(raw.trim_start_matches('/'))
        .map_err(|_| Missing::Report(format!("not a report path: {raw}")))?;
    if !is_markdown(path.as_str()) {
        return Err(Missing::Report(format!("not a report: {raw}")));
    }
    Ok(path)
}

/// Load the report at `path`, refusing what isn't a report.
pub(crate) fn load(folder: &OpenFolder, path: &VaultPath) -> Result<Report, Missing> {
    let report = folder
        .report_root()
        .load(path)
        .map_err(|e| Missing::Report(e.to_string()))?;
    if report.is_report() {
        Ok(report)
    } else {
        Err(Missing::Report(format!(
            "{path} is not a report (no `type: report`)"
        )))
    }
}

/// One block, for `GET /api/report`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct BlockInfo {
    pub id: String,
    pub ordinal: usize,
    /// The 1-based file line of its opening fence.
    pub line: usize,
    /// Its body text.
    pub source: String,
    /// The copyable hledger command; `None` for Reporter's own commands.
    pub command: Option<String>,
    pub native: bool,
    /// Why its source doesn't validate.
    pub error: Option<String>,
    /// A name for people: its `title=`, the heading above it, or its command.
    pub title: String,
}

/// `GET /api/report`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportInfo {
    pub path: String,
    pub title: String,
    pub url: String,
    pub view: View,
    pub default_view: View,
    pub journals: Vec<String>,
    pub outside: Vec<String>,
    pub blocks: Vec<BlockInfo>,
    pub warnings: Vec<String>,
    pub problems: Vec<String>,
    /// No journal is named and none can be chosen: the report
    /// shows one "Choose…" line, not the list of every candidate.
    pub no_journal: bool,
    /// `journal:` entries that start with `/` (they depend on the folder
    /// opened; the problems drawer offers "Make relative").
    pub root_journals: Vec<String>,
}

/// One report's blocks and journals.
pub(crate) fn info(folder: &OpenFolder, path: &VaultPath) -> Result<ReportInfo, Missing> {
    let report = load(folder, path)?;
    let root = folder.report_root();
    let mut problems = Vec::new();
    let mut no_journal = false;
    let journals = match root.resolve_journals(path, &report.frontmatter) {
        Ok(journals) => journals.paths,
        Err(InputsError::NoJournal { .. }) => {
            no_journal = true;
            Vec::new()
        }
        Err(error) => {
            problems.push(error.to_string());
            Vec::new()
        }
    };
    let outside = if journals.is_empty() {
        Vec::new()
    } else {
        match folder.inputs(&journals) {
            Ok(inputs) => inputs.outside_files().to_vec(),
            Err(error) => {
                problems.push(error.to_string());
                Vec::new()
            }
        }
    };
    let args = root.args(path);
    let titles = reporter_core::report::block_titles(&report);
    let blocks = report
        .blocks
        .iter()
        .map(|block| {
            let spec = block.body.data_spec(&args);
            BlockInfo {
                title: titles.get(block.ordinal).cloned().unwrap_or_default(),
                id: block.id.clone(),
                ordinal: block.ordinal,
                line: block.line,
                source: block.body_text.clone(),
                command: spec.as_ref().ok().and_then(|s| command_line(s, &journals)),
                native: matches!(spec, Ok(DataSpec::Native(_))),
                error: spec.err().map(|e| e.to_string()),
            }
        })
        .collect();
    let warnings = report
        .warnings
        .iter()
        .map(ToString::to_string)
        .chain(report.blocks.iter().flat_map(|b| {
            // "Block “Visitors” (line 42): Line has no option `show`": the
            // block by its name, the line in the file (a body line counts
            // from the line after the opening fence).
            let name = titles
                .get(b.ordinal)
                .cloned()
                .unwrap_or_else(|| b.id.clone());
            b.body.warnings.iter().map(move |w| match w.line {
                Some(line) => format!("Block “{name}” (line {}): {}", b.line + line, w.message),
                None => format!("Block “{name}”: {}", w.message),
            })
        }))
        .collect();
    let default_view = View::default_of(&report.frontmatter);
    Ok(ReportInfo {
        path: path.to_string(),
        title: title_of(path, &report),
        url: page_url(path.as_str()),
        view: folder.views().get(path.as_str()).unwrap_or(default_view),
        default_view,
        journals: journals.iter().map(ToString::to_string).collect(),
        outside,
        blocks,
        warnings,
        problems,
        no_journal,
        root_journals: reporter_core::edit::journal::root_based(&report.frontmatter),
    })
}

/// The command a user can paste in a terminal at the folder: `hledger`,
/// the canonical source, one `-f` per journal. `None` for Reporter's own
/// commands (computed by Reporter, not hledger).
pub(crate) fn command_line(spec: &DataSpec, journals: &[VaultPath]) -> Option<String> {
    let DataSpec::Hledger(_) = spec else {
        return None;
    };
    let files: String = journals
        .iter()
        .map(|j| {
            let quoted = shlex::try_quote(j.as_str()).map_or_else(
                |_| format!("'{}'", j.as_str().replace('\'', r"'\''")),
                std::borrow::Cow::into_owned,
            );
            format!(" -f {quoted}")
        })
        .collect();
    Some(format!("hledger {}{files}", spec.to_source_string()))
}

/// Which blocks to render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Selector {
    All,
    Id(String),
    Ordinal(usize),
}

/// One block rendered (the wire shape the widget and the SPA read).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct BlockResult {
    pub id: String,
    pub ordinal: usize,
    /// A hash of everything below: equal results, equal generations.
    pub generation: String,
    pub svg: Option<String>,
    pub html: Option<String>,
    /// The block's first display is a table or template, so its HTML goes
    /// above the charts (both show when a block has both).
    #[serde(rename = "htmlFirst")]
    pub html_first: bool,
    /// A name for people (the Excel sheet's): see [`BlockInfo::title`].
    pub title: String,
    /// A display asks for `fill=yes`: the page measures the cell's spare
    /// height and asks for the block again at that height.
    pub fill: bool,
    pub alt: String,
    /// The table (exact amounts and styles).
    pub table: Option<Value>,
    /// The table as a spreadsheet grid (Excel export).
    pub grid: Option<Value>,
    pub warnings: Vec<String>,
    /// What the block's charts leave out with nothing to fix (amounts a
    /// report at cost couldn't convert): the expanded view and the editor
    /// say it, the page doesn't.
    pub notes: Vec<String>,
    pub command: Option<String>,
    pub native: bool,
    pub error: Option<String>,
    /// What the block is waiting for instead of failing:
    /// `"journal"` when the report has none, so the page shows a quiet
    /// placeholder rather than the same error on every block.
    pub needs: Option<&'static str>,
}

/// What a block says while its report has no journal.
pub(crate) const NEEDS_JOURNAL: &str = "This report has no journal yet.";

/// `POST /api/blocks/render-all`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ReportRender {
    pub path: String,
    pub title: String,
    pub blocks: Vec<BlockResult>,
    /// "reads … from outside the folder: …", when it does.
    pub notice: Option<String>,
    pub problems: Vec<String>,
}

/// Render `selector`'s blocks of the report at `path`, `width` px wide, or
/// each at its own width in `widths` (by ordinal: a dashboard's blocks
/// differ, and a picture drawn narrow and scaled up has giant text).
/// Blocks run side by side, at most [`MAX_RENDER_THREADS`] at once.
pub(crate) fn render(
    folder: &OpenFolder,
    engines: &Engines,
    path: &VaultPath,
    width: Option<u32>,
    sizes: &Sizes,
    selector: &Selector,
) -> Result<ReportRender, Missing> {
    let report = load(folder, path)?;
    render_report(folder, engines, path, &report, width, sizes, selector)
}

/// Each block's own size, by ordinal (0 or missing: the default): its
/// width (a dashboard's blocks differ) and, for a `fill=yes` block, the
/// height its cell has to spare.
#[derive(Debug, Clone, Default)]
pub(crate) struct Sizes {
    pub widths: Vec<u32>,
    pub heights: Vec<u32>,
}

/// [`render`] over a report already in memory: the editor's live preview
/// renders the text being edited, not the file. MERGE SEAM (editor)
pub(crate) fn render_report(
    folder: &OpenFolder,
    engines: &Engines,
    path: &VaultPath,
    report: &Report,
    width: Option<u32>,
    sizes: &Sizes,
    selector: &Selector,
) -> Result<ReportRender, Missing> {
    let blocks: Vec<&Block> = match selector {
        Selector::All => report.blocks.iter().collect(),
        Selector::Id(id) => vec![
            report
                .block(id)
                .ok_or_else(|| Missing::Block(format!("{path} has no block {id}")))?,
        ],
        Selector::Ordinal(n) => vec![
            report
                .blocks
                .get(*n)
                .ok_or_else(|| Missing::Block(format!("{path} has no block number {n}")))?,
        ],
    };
    let inputs = match report_inputs(folder, path, report) {
        Ok(inputs) => inputs,
        Err(error) => {
            // No journal at all is a state, not an error: one
            // quiet line per block, and the report offers a chooser.
            let none = matches!(error, InputsError::NoJournal { .. });
            let (problem, needs) = if none {
                (NEEDS_JOURNAL.to_string(), Some("journal"))
            } else {
                (error.to_string(), None)
            };
            let blocks = blocks
                .iter()
                .map(|b| BlockResult {
                    needs,
                    ..failed(b, None, false, problem.clone())
                })
                .collect();
            return Ok(ReportRender {
                path: path.to_string(),
                title: title_of(path, report),
                blocks: titled(blocks, report),
                notice: None,
                problems: if none { Vec::new() } else { vec![problem] },
            });
        }
    };
    let (hints, hint_warnings) = inputs.account_hints();
    let base = RenderContext {
        width: width
            .unwrap_or(reporter_core::render::DEFAULT_WIDTH)
            .clamp(WIDTH_RANGE.0, WIDTH_RANGE.1),
        theme: ThemeMode::Live,
        today: Some(local_today()),
        hints,
        ..RenderContext::new(String::new())
    };
    let job = Job {
        folder,
        engines,
        path,
        journals: inputs.journals(),
        inputs: &inputs,
        base: &base,
        sizes,
    };
    let results: Vec<BlockResult> =
        side_by_side(&blocks, render_threads(), |block| job.block(block))
            .into_iter()
            .zip(&blocks)
            .map(|(result, block)| {
                result.unwrap_or_else(|| {
                    failed(
                        block,
                        None,
                        false,
                        "rendering this block failed".to_string(),
                    )
                })
            })
            .collect();
    Ok(ReportRender {
        path: path.to_string(),
        title: title_of(path, report),
        blocks: titled(results, report),
        notice: outside_notice(&inputs),
        problems: hint_warnings.iter().map(ToString::to_string).collect(),
    })
}

/// The most blocks of one report run at once.
const MAX_RENDER_THREADS: usize = 4;

/// How many blocks of one report run at once on this computer.
fn render_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(MAX_RENDER_THREADS)
}

/// `run` over `items` on at most `threads` threads (a natively computed
/// block works on its own copy of the journal, so a long report must not
/// hold one per block): the results in the items' order, `None` where `run`
/// panicked.
fn side_by_side<T: Sync, R: Send + Sync>(
    items: &[T],
    threads: usize,
    run: impl Fn(&T) -> R + Sync,
) -> Vec<Option<R>> {
    let next = AtomicUsize::new(0);
    let results: Vec<OnceLock<R>> = items.iter().map(|_| OnceLock::new()).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads.clamp(1, items.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some((item, slot)) = items.get(at).zip(results.get(at)) else {
                        break;
                    };
                    // The panic hook has said it; the other blocks still run.
                    if let Ok(result) = catch_unwind(AssertUnwindSafe(|| run(item))) {
                        let _ = slot.set(result);
                    }
                }
            });
        }
    });
    results.into_iter().map(OnceLock::into_inner).collect()
}

/// The journals `report` (at `path`) reads, pre-flighted: from the folder's
/// cache when nothing changed since.
///
/// # Errors
/// Why there are none ([`InputsError::NoJournal`]) or they can't be read.
pub(crate) fn report_inputs(
    folder: &OpenFolder,
    path: &VaultPath,
    report: &Report,
) -> Result<Arc<Inputs>, InputsError> {
    let journals = folder
        .report_root()
        .resolve_journals(path, &report.frontmatter)?;
    folder.inputs(&journals.paths)
}

/// `results` with each block's title (by ordinal).
fn titled(mut results: Vec<BlockResult>, report: &Report) -> Vec<BlockResult> {
    let titles = reporter_core::report::block_titles(report);
    for result in &mut results {
        if let Some(title) = titles.get(result.ordinal) {
            result.title.clone_from(title);
        }
    }
    results
}

/// What every block of one render shares.
struct Job<'a> {
    folder: &'a OpenFolder,
    engines: &'a Engines,
    path: &'a VaultPath,
    journals: &'a [VaultPath],
    inputs: &'a Arc<Inputs>,
    base: &'a RenderContext,
    /// Each block's own width and fill height, by ordinal.
    sizes: &'a Sizes,
}

impl Job<'_> {
    fn block(&self, block: &Block) -> BlockResult {
        let root = self.folder.report_root();
        let spec = match block.body.data_spec(&root.args(self.path)) {
            Ok(spec) => spec,
            Err(error) => return failed(block, None, false, error.to_string()),
        };
        let command = command_line(&spec, self.journals);
        let native = matches!(spec, DataSpec::Native(_));
        let table = match self.engines.run(&spec, self.inputs) {
            Ok(table) => table,
            Err(error) => return failed(block, command, native, error),
        };
        let ctx = RenderContext {
            id: block.id.clone(),
            templates: root.block_templates(self.path, &block.body),
            height: self
                .sizes
                .heights
                .get(block.ordinal)
                .filter(|h| **h > 0)
                .map_or(self.base.height, |h| Some((*h).clamp(60, 2400))),
            width: self
                .sizes
                .widths
                .get(block.ordinal)
                .filter(|w| **w > 0)
                .map_or(self.base.width, |w| {
                    (*w).clamp(WIDTH_RANGE.0, WIDTH_RANGE.1)
                }),
            ..self.base.clone()
        };
        let render = render_block(&block.body, &table, &ctx);
        let html = render
            .parts
            .iter()
            .filter_map(|p| p.html.as_deref())
            .collect::<Vec<_>>();
        let html_first = render
            .parts
            .iter()
            .find(|p| p.svg.is_some() || p.html.is_some())
            .is_some_and(|p| p.html.is_some());
        let warnings = block
            .body
            .warnings
            .iter()
            .chain(render.parts.iter().flat_map(|p| &p.warnings))
            .map(ToString::to_string)
            .collect();
        let notes = render.notes().into_iter().map(str::to_string).collect();
        finish(BlockResult {
            id: block.id.clone(),
            ordinal: block.ordinal,
            generation: String::new(),
            svg: render.svg,
            html: (!html.is_empty()).then(|| html.concat()),
            html_first,
            title: String::new(),
            fill: block.body.displays.iter().any(|d| {
                d.option(reporter_core::blocks::FILL_OPTION)
                    .and_then(reporter_core::blocks::parse_bool)
                    == Some(true)
            }),
            alt: render.alt_text,
            table: Some(table.to_json()),
            grid: Some(table.to_grid_json()),
            warnings,
            notes,
            command,
            native,
            error: None,
            needs: None,
        })
    }
}

/// A block that has no table: why.
fn failed(block: &Block, command: Option<String>, native: bool, error: String) -> BlockResult {
    finish(BlockResult {
        id: block.id.clone(),
        ordinal: block.ordinal,
        generation: String::new(),
        svg: None,
        html: None,
        html_first: false,
        title: String::new(),
        fill: false,
        alt: String::new(),
        table: None,
        grid: None,
        warnings: block
            .body
            .warnings
            .iter()
            .map(ToString::to_string)
            .collect(),
        notes: Vec::new(),
        command,
        native,
        error: Some(error),
        needs: None,
    })
}

/// Stamp a result with its generation.
fn finish(mut result: BlockResult) -> BlockResult {
    let mut hash = Sha256::new();
    for part in [
        result.id.as_str(),
        result.svg.as_deref().unwrap_or(""),
        result.html.as_deref().unwrap_or(""),
        result.error.as_deref().unwrap_or(""),
        result.command.as_deref().unwrap_or(""),
        if result.html_first { "html-first" } else { "" },
    ] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    for said in result.warnings.iter().chain(&result.notes) {
        hash.update(said.as_bytes());
        hash.update([0]);
    }
    if let Some(table) = &result.table {
        hash.update(table.to_string().as_bytes());
    }
    let digest = hash.finalize();
    result.generation = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_urls_follow_mbr() {
        assert_eq!(page_url("reports/health.md"), "/reports/health/");
        assert_eq!(page_url("top.md"), "/top/");
        assert_eq!(page_url("reports/index.md"), "/reports/");
        assert_eq!(
            page_url("My Reports/Q1 & Q2.md"),
            "/My%20Reports/Q1%20%26%20Q2/"
        );
    }

    #[test]
    fn the_home_folder_is_a_tilde_and_its_siblings_are_not() {
        let home = std::env::home_dir().expect("a home folder");
        let shown = |path: &std::path::Path| tilde(&path.display().to_string());
        assert_eq!(shown(&home), "~");
        let books = home.join("books");
        assert_eq!(
            shown(&books),
            format!("~{}books", std::path::MAIN_SEPARATOR)
        );
        let sibling = std::path::PathBuf::from(format!("{}-two", home.display()));
        assert_eq!(shown(&sibling), sibling.display().to_string());
    }

    #[test]
    fn report_paths_are_relative_markdown_inside() {
        assert!(report_path("reports/a.md").is_ok());
        assert!(report_path("/reports/a.md").is_ok());
        assert!(report_path("../x.md").is_err());
        assert!(report_path("books.journal").is_err());
    }

    #[test]
    fn a_long_report_runs_a_few_blocks_at_a_time_in_order() {
        let (running, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let items: Vec<usize> = (0..40).collect();
        let results = side_by_side(&items, 4, |n| {
            most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(2));
            running.fetch_sub(1, Ordering::SeqCst);
            assert!(*n != 7, "one block panics");
            n * 10
        });
        let expected: Vec<Option<usize>> =
            items.iter().map(|n| (*n != 7).then_some(n * 10)).collect();
        assert_eq!(results, expected);
        let most = most.load(Ordering::SeqCst);
        assert!((2..=4).contains(&most), "{most} at once");
        assert!(side_by_side(&[] as &[usize], 4, |n| *n).is_empty());
        assert!((1..=MAX_RENDER_THREADS).contains(&render_threads()));
    }

    #[test]
    fn the_command_quotes_journals() {
        let spec = DataSpec::from_words(&["bal", "expenses", "-M"]).expect("valid");
        let journals = vec![
            VaultPath::new("all.journal").expect("path"),
            VaultPath::new("my books/x.journal").expect("path"),
        ];
        let line = command_line(&spec, &journals).expect("hledger");
        assert!(line.starts_with("hledger bal"), "{line}");
        assert!(
            line.ends_with(" -f all.journal -f 'my books/x.journal'"),
            "{line}"
        );
        let native = DataSpec::from_words(&["trial-balance"]).expect("valid");
        assert_eq!(command_line(&native, &journals), None);
    }
}
