//! What the API answers about reports: the folder's list, one report's
//! blocks, and blocks rendered.
//!
//! A render reads the report fresh, resolves and pre-flights its journals
//! (cached by the folder until the watcher sees a change), validates each
//! block through the allowlist (the only way to hledger), runs it (natively,
//! computed again each time; hledger, with its results cached by argv and
//! every source's fingerprint, only for what the native engine doesn't
//! compute), and draws it with the live theme's colours and the journals'
//! account hints. Each result carries a `generation`, a hash of what it
//! shows, so the widget swaps only the blocks that changed.

use std::path::Path;
use std::sync::Arc;
#[cfg(feature = "hledger")]
use std::sync::OnceLock;

use ledgeline_core::vault::VaultPath;
use reporter_core::engine::{Engine, EngineError};
#[cfg(feature = "hledger")]
use reporter_core::engine::{HledgerEngine, run_found};
use reporter_core::show::{
    self, BlockInfo, Export, ExportError, Exported, Show, block_infos, title_of,
};
pub(crate) use reporter_core::show::{
    Missing, NEEDS_JOURNAL, ReportRender, Selector, Sizes, WIDTH_RANGE, command_line, report_path,
};
use reporter_core::{DataSpec, DataTable, Inputs, InputsError, NativeEngine, Report};
use serde::Serialize;

use super::folder::OpenFolder;
use super::vault::View;
#[cfg(any(feature = "hledger", feature = "ai"))]
pub(crate) use crate::session::candidates;
use crate::session::local_now;
pub(crate) use crate::session::local_today;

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
    /// Run one validated block. `pub(crate)` for the assistant's
    /// `run_source`.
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
    let (reports, truncated) = show::reports(folder.report_root());
    let reports = reports
        .into_iter()
        .map(|(path, report)| {
            let entry = entry(folder, &path, &report);
            (path, report, entry)
        })
        .collect();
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

/// Load the report at `path`, refusing what isn't a report.
pub(crate) fn load(folder: &OpenFolder, path: &VaultPath) -> Result<Report, Missing> {
    show::load(folder.report_root(), path)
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
    let titles = reporter_core::report::block_titles(&report);
    let blocks = block_infos(root, path, &report, &journals);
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

/// Render `selector`'s blocks of the report at `path`, `width` px wide, or
/// each at its own width in `widths` (by ordinal: a dashboard's blocks
/// differ, and a picture drawn narrow and scaled up has giant text).
/// Blocks run side by side, a few at once ([`Show::draw`]).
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

/// [`render`] over a report already in memory: the editor's live preview
/// renders the text being edited, not the file.
pub(crate) fn render_report(
    folder: &OpenFolder,
    engines: &Engines,
    path: &VaultPath,
    report: &Report,
    width: Option<u32>,
    sizes: &Sizes,
    selector: &Selector,
) -> Result<ReportRender, Missing> {
    Show {
        root: folder.report_root(),
        path,
        report,
        run: &|spec, inputs| engines.run(spec, inputs),
        today: &local_today(),
        width,
        sizes,
    }
    .draw(selector, || report_inputs(folder, path, report))
}

/// The report at `path` as an Excel workbook ([`Show::workbook`]).
pub(crate) fn workbook(
    folder: &OpenFolder,
    engines: &Engines,
    path: &VaultPath,
) -> Result<Exported, ExportError> {
    let report = load(folder, path)?;
    Show {
        root: folder.report_root(),
        path,
        report: &report,
        run: &|spec, inputs| engines.run(spec, inputs),
        today: &local_today(),
        width: None,
        sizes: &Sizes::default(),
    }
    .workbook(
        &Selector::All,
        || report_inputs(folder, path, &report),
        Export {
            file: path.as_str(),
            now: &local_now(),
            charts: true,
        },
    )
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
