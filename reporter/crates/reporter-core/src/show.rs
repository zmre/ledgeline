//! A report's blocks as something to put on a page: run, drawn, and with
//! everything a page says beside each.
//!
//! What Reporter's own window, its widgets and Ledgeline's Custom tab share.
//! The caller brings the engine ([`Run`]) and the pre-flighted journals, so
//! each keeps its own caches, and decides for itself what may run. A block's
//! source only ever reaches the engine through the allowlist
//! ([`crate::spec`]).
//!
//! The figures are drawn with the live theme's colours: a page restyles them
//! by restyling itself ([`ThemeMode::Live`]).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use ledgeline_core::vault::VaultPath;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::render::{DEFAULT_WIDTH, SheetChart, sheet_charts};
use crate::report::block_titles;
use crate::workbook::{self, Cover, Sheet, WorkbookError};
use crate::{
    Block, DataSpec, DataTable, Inputs, InputsError, RenderContext, Report, ReportRoot, ThemeMode,
    render_block,
};

/// The narrowest and widest a block is laid out at.
pub const WIDTH_RANGE: (u32, u32) = (240, 2400);

/// Every report under `root`, read, sorted by path; and whether the scan
/// stopped short.
#[must_use]
pub fn reports(root: &ReportRoot) -> (Vec<(VaultPath, Report)>, bool) {
    let (paths, truncated) = root.report_paths();
    let mut reports: Vec<_> = paths
        .into_iter()
        .filter_map(|path| {
            let report = root.load(&path).ok()?;
            Some((path, report))
        })
        .collect();
    reports.sort_by_cached_key(|(path, _)| path.to_string());
    (reports, truncated)
}

/// Whether `path` is a markdown file by its name.
#[must_use]
pub fn is_markdown(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

/// A report's title: `title:`, else its file name without `.md`.
#[must_use]
pub fn title_of(path: &VaultPath, report: &Report) -> String {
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

/// Why a report can't be answered for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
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
///
/// # Errors
/// [`Missing::Report`].
pub fn report_path(raw: &str) -> Result<VaultPath, Missing> {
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
///
/// # Errors
/// [`Missing::Report`].
pub fn load(root: &ReportRoot, path: &VaultPath) -> Result<Report, Missing> {
    let report = root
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

/// One block of a report, without its figures.
#[derive(Debug, Clone, Serialize)]
pub struct BlockInfo {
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

/// `report`'s blocks (it is at `path`), with the names people know them by.
/// `journals` are the ones it reads, for the copyable commands.
#[must_use]
pub fn block_infos(
    root: &ReportRoot,
    path: &VaultPath,
    report: &Report,
    journals: &[VaultPath],
) -> Vec<BlockInfo> {
    let args = root.args(path);
    let titles = block_titles(report);
    report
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
                command: spec.as_ref().ok().and_then(|s| command_line(s, journals)),
                native: matches!(spec, Ok(DataSpec::Native(_))),
                error: spec.err().map(|e| e.to_string()),
            }
        })
        .collect()
}

/// The command a user can paste in a terminal at the folder: `hledger`,
/// the canonical source, one `-f` per journal. `None` for Reporter's own
/// commands (computed by Reporter, not hledger).
#[must_use]
pub fn command_line(spec: &DataSpec, journals: &[VaultPath]) -> Option<String> {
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

/// Which blocks to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    All,
    Id(String),
    Ordinal(usize),
}

/// One block rendered (the wire shape the widget and the SPA read).
#[derive(Debug, Clone, Serialize)]
pub struct BlockResult {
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
    /// The table as a spreadsheet grid (the expanded view's sheet).
    pub grid: Option<Value>,
    /// Whether a workbook can have its chart ([`Export::charts`]). Ledgeline
    /// asks; Reporter's pages don't.
    #[serde(skip)]
    pub in_excel: bool,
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
pub const NEEDS_JOURNAL: &str = "This report has no journal yet.";

/// What a block says when working it out broke.
const FAILED: &str = "rendering this block failed";

/// Blocks of one report, drawn.
#[derive(Debug, Clone, Serialize)]
pub struct ReportRender {
    pub path: String,
    pub title: String,
    pub blocks: Vec<BlockResult>,
    /// "reads … from outside the folder: …", when it does.
    pub notice: Option<String>,
    pub problems: Vec<String>,
}

/// Each block's own size, by ordinal (0 or missing: the default): its
/// width (a dashboard's blocks differ) and, for a `fill=yes` block, the
/// height its cell has to spare.
#[derive(Debug, Clone, Default)]
pub struct Sizes {
    pub widths: Vec<u32>,
    pub heights: Vec<u32>,
}

/// Runs one validated block over its journals, or says why it can't.
pub type Run<'a> = &'a (dyn Fn(&DataSpec, &Inputs) -> Result<DataTable, String> + Sync);

/// A report to draw blocks of, and how.
#[derive(Clone, Copy)]
pub struct Show<'a> {
    /// The folder it is in.
    pub root: &'a ReportRoot,
    /// Where it is there.
    pub path: &'a VaultPath,
    /// The report: the file as read, or a text being edited.
    pub report: &'a Report,
    /// The engine.
    pub run: Run<'a>,
    /// Today (`YYYY-MM-DD`), for the displays that count from it.
    pub today: &'a str,
    /// How wide each block is drawn, in px; `None` for the default.
    pub width: Option<u32>,
    /// Blocks with a size of their own.
    pub sizes: &'a Sizes,
}

impl Show<'_> {
    fn chosen(&self, selector: &Selector) -> Result<Vec<&Block>, Missing> {
        let Self { path, report, .. } = self;
        Ok(match selector {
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
        })
    }

    /// `selector`'s blocks as an Excel workbook ([`crate::workbook`]): the
    /// same blocks, engine and journals as [`Show::draw`].
    ///
    /// A block that fails has no sheet, and the cover says why.
    ///
    /// # Errors
    /// [`ExportError`].
    pub fn workbook(
        self,
        selector: &Selector,
        inputs: impl FnOnce() -> Result<Arc<Inputs>, InputsError>,
        export: Export<'_>,
    ) -> Result<Exported, ExportError> {
        let Export { file, now, charts } = export;
        let blocks = self.chosen(selector)?;
        let titles = block_titles(self.report);
        let title = |block: &Block| titles.get(block.ordinal).cloned().unwrap_or_default();
        let name = title_of(self.path, self.report);
        let one = match (selector, blocks.as_slice()) {
            (Selector::All, _) => None,
            (_, [only]) => Some(title(only)),
            _ => None,
        };
        let mut cover = Cover {
            report: match one {
                Some(_) => format!("{name} ({file})"),
                None => file.to_string(),
            },
            title: one.unwrap_or(name),
            journals: Vec::new(),
            exported: now.to_string(),
            notes: Vec::new(),
        };
        type Outcome = Result<(DataTable, Vec<SheetChart>), String>;
        let ran: Vec<Outcome> = match inputs() {
            Err(error) => {
                let why = match error {
                    InputsError::NoJournal { .. } => NEEDS_JOURNAL.to_string(),
                    other => other.to_string(),
                };
                blocks.iter().map(|_| Err(why.clone())).collect()
            }
            Ok(inputs) => {
                cover.journals = inputs.journals().iter().map(ToString::to_string).collect();
                cover
                    .notes
                    .extend(outside_notice(&inputs).map(|notice| ("Note".to_string(), notice)));
                let base = RenderContext {
                    today: Some(self.today.to_string()),
                    hints: inputs.account_hints().0,
                    ..RenderContext::new(String::new())
                };
                let job = Job {
                    root: self.root,
                    run: self.run,
                    path: self.path,
                    journals: inputs.journals(),
                    inputs: &inputs,
                    base: &base,
                    sizes: self.sizes,
                };
                side_by_side(&blocks, render_threads(), |block| {
                    let (_, table) = job.table(block).map_err(|failure| failure.error)?;
                    let charts = if charts {
                        sheet_charts(&block.body, &table, &base)
                    } else {
                        Vec::new()
                    };
                    Ok((table, charts))
                })
                .into_iter()
                .map(|ran| ran.unwrap_or_else(|| Err(FAILED.to_string())))
                .collect()
            }
        };
        let mut sheets = Vec::new();
        let mut failed = Vec::new();
        for (block, ran) in blocks.iter().zip(&ran) {
            match ran {
                Ok((table, charts)) => sheets.push(Sheet {
                    title: title(block),
                    table,
                    charts: charts.clone(),
                }),
                Err(why) => failed.push((title(block), why.clone())),
            }
        }
        cover.notes.extend(
            failed
                .iter()
                .map(|(title, why)| (title.clone(), format!("not exported: {why}"))),
        );
        Ok(Exported {
            bytes: workbook::write(&cover, &sheets)?,
            sheets: sheets.len(),
            failed,
        })
    }

    /// Draw `selector`'s blocks, side by side, a few at once. `inputs` gives
    /// the report's journals, pre-flighted; it isn't asked for a block that
    /// isn't there.
    ///
    /// A block that can't be drawn is a result with its reason, and so is
    /// every block when the journals can't be read.
    ///
    /// # Errors
    /// [`Missing::Block`].
    pub fn draw(
        self,
        selector: &Selector,
        inputs: impl FnOnce() -> Result<Arc<Inputs>, InputsError>,
    ) -> Result<ReportRender, Missing> {
        let Self {
            root,
            path,
            report,
            run,
            today,
            width,
            sizes,
        } = self;
        let blocks = self.chosen(selector)?;
        let inputs = match inputs() {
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
                .unwrap_or(DEFAULT_WIDTH)
                .clamp(WIDTH_RANGE.0, WIDTH_RANGE.1),
            theme: ThemeMode::Live,
            today: Some(today.to_string()),
            hints,
            ..RenderContext::new(String::new())
        };
        let job = Job {
            root,
            run,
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
                    result.unwrap_or_else(|| failed(block, None, false, FAILED.to_string()))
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
}

/// How to write a workbook ([`Show::workbook`]).
#[derive(Debug, Clone, Copy)]
pub struct Export<'a> {
    /// What the user knows the report's file by, for the cover.
    pub file: &'a str,
    /// The time on their clock (`YYYY-MM-DD HH:MM`), for the cover.
    pub now: &'a str,
    /// Draw the charts Excel can beside their tables; without them the sheets
    /// hold the tables alone.
    pub charts: bool,
}

/// A workbook of a report ([`Show::workbook`]).
#[derive(Debug)]
pub struct Exported {
    /// The `.xlsx` file.
    pub bytes: Vec<u8>,
    /// How many of the blocks have a sheet.
    pub sheets: usize,
    /// Why each other block has none, by its title.
    pub failed: Vec<(String, String)>,
}

/// Why there is no workbook.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// No such block.
    #[error("{0}")]
    Missing(Missing),
    /// The writer refused.
    #[error(transparent)]
    Workbook(#[from] WorkbookError),
}

impl From<Missing> for ExportError {
    fn from(missing: Missing) -> Self {
        Self::Missing(missing)
    }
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

/// The notice for files a report's journals read from outside the folder,
/// by their spellings from it, or `None` when there are none.
#[must_use]
pub fn outside_notice(inputs: &Inputs) -> Option<String> {
    match inputs.outside_files() {
        [] => None,
        files => Some(format!(
            "reads {} from outside the folder: {}",
            if files.len() == 1 {
                "a file".to_string()
            } else {
                format!("{} files", files.len())
            },
            files.join(", ")
        )),
    }
}

/// `results` with each block's title (by ordinal).
fn titled(mut results: Vec<BlockResult>, report: &Report) -> Vec<BlockResult> {
    let titles = block_titles(report);
    for result in &mut results {
        if let Some(title) = titles.get(result.ordinal) {
            result.title.clone_from(title);
        }
    }
    results
}

/// What every block of one render shares.
struct Job<'a> {
    root: &'a ReportRoot,
    run: Run<'a>,
    path: &'a VaultPath,
    journals: &'a [VaultPath],
    inputs: &'a Inputs,
    base: &'a RenderContext,
    /// Each block's own width and fill height, by ordinal.
    sizes: &'a Sizes,
}

/// How a block was run.
struct Ran {
    /// See [`BlockResult::command`].
    command: Option<String>,
    native: bool,
}

/// Why a block has no table.
struct Failure {
    ran: Ran,
    error: String,
}

impl Job<'_> {
    /// Validate and run `block`.
    fn table(&self, block: &Block) -> Result<(Ran, DataTable), Failure> {
        let spec = block
            .body
            .data_spec(&self.root.args(self.path))
            .map_err(|error| Failure {
                ran: Ran {
                    command: None,
                    native: false,
                },
                error: error.to_string(),
            })?;
        let ran = Ran {
            command: command_line(&spec, self.journals),
            native: matches!(spec, DataSpec::Native(_)),
        };
        match (self.run)(&spec, self.inputs) {
            Ok(table) => Ok((ran, table)),
            Err(error) => Err(Failure { ran, error }),
        }
    }

    fn block(&self, block: &Block) -> BlockResult {
        let (Ran { command, native }, table) = match self.table(block) {
            Ok(ran) => ran,
            Err(Failure { ran, error }) => {
                return failed(block, ran.command, ran.native, error);
            }
        };
        let ctx = RenderContext {
            id: block.id.clone(),
            templates: self.root.block_templates(self.path, &block.body),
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
                d.option(crate::blocks::FILL_OPTION)
                    .and_then(crate::blocks::parse_bool)
                    == Some(true)
            }),
            alt: render.alt_text,
            table: Some(table.to_json()),
            grid: Some(table.to_grid_json()),
            in_excel: render.parts.iter().any(|part| part.in_excel),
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
        in_excel: false,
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
}
