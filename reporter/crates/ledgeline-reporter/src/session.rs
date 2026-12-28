//! What `query` and `check` share: the root, a lazily found hledger, and
//! running one report's blocks.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use ledgeline_core::accrual::receivables::Matching;
#[cfg(any(feature = "hledger", feature = "ai"))]
use ledgeline_core::hledger::sibling_hledger;
use ledgeline_core::ui_prefs::{self, LedgerSlot, RECEIVABLE_MATCHING, Schema, UiPrefsSession};
use ledgeline_core::vault::VaultPath;
use ledgeline_shell::AppDirs;
use reporter_core::engine::{Engine, EngineError};
#[cfg(feature = "hledger")]
use reporter_core::engine::{HledgerEngine, run_found};
use reporter_core::{
    Block, DataSpec, DataTable, Inputs, NativeEngine, Report, ReportRoot, SourceError,
};

/// The environment variable naming the hledger to run, as in Ledgeline.
#[cfg(any(feature = "hledger", feature = "ai"))]
const HLEDGER_ENV: &str = "LEDGELINE_HLEDGER";

/// The engine for what the native one doesn't compute. A build without
/// hledger never has one: [`Session::engine`] is always its error.
#[cfg(not(feature = "hledger"))]
type HledgerEngine = std::convert::Infallible;

/// A root and, when first needed, its engine.
pub struct Session {
    root: ReportRoot,
    dir: PathBuf,
    engine: OnceCell<Result<HledgerEngine, EngineError>>,
    /// Reporter's own commands: no hledger needed.
    native: NativeEngine,
    /// The day the blocks count from, when it isn't the real one.
    today: Option<String>,
}

impl Session {
    /// A session over the folder `dir` (canonical), reading files outside it
    /// as Ledgeline does.
    pub fn new(dir: PathBuf) -> Self {
        Self::over(ReportRoot::local(&dir), dir)
    }

    /// A session over the folder `dir` (canonical) that refuses every file
    /// outside it.
    pub fn inside_only(dir: PathBuf) -> Self {
        Self::over(ReportRoot::local_inside_only(&dir), dir)
    }

    fn over(root: ReportRoot, dir: PathBuf) -> Self {
        root.set_receivable_matching(shared_matching(&AppDirs::from_env()));
        Self {
            root,
            dir,
            engine: OnceCell::new(),
            native: NativeEngine::new(local_today),
            today: None,
        }
    }

    /// This session with `today` (`--today`, `YYYY-MM-DD`) as today for the
    /// blocks it runs, on both engines; the real day when `None`.
    #[must_use]
    pub fn with_today(self, today: Option<&str>) -> Self {
        match today {
            Some(day) => Self {
                native: NativeEngine::fixed(day),
                today: Some(day.to_string()),
                ..self
            },
            None => self,
        }
    }

    pub fn root(&self) -> &ReportRoot {
        &self.root
    }

    /// The report at `file` (an existing path) as a vault path, when it is
    /// inside the root.
    pub fn vault_path(&self, file: &Path) -> Option<VaultPath> {
        VaultPath::from_absolute(&self.dir, file).ok()
    }

    /// The engine, found the first time it is asked for: `$LEDGELINE_HLEDGER`,
    /// the hledger beside this binary, then `hledger` on `$PATH`.
    pub fn engine(&self) -> Result<&HledgerEngine, &EngineError> {
        self.engine
            .get_or_init(|| find_engine(self.today.as_deref()))
            .as_ref()
    }

    /// Whether running `spec` needs hledger: an hledger command the native
    /// engine doesn't compute.
    pub fn needs_hledger(&self, spec: &DataSpec) -> bool {
        match spec {
            DataSpec::Hledger(hledger) => !self.native.computes(hledger),
            DataSpec::Native(_) => false,
        }
    }

    /// Validate one block's source.
    pub fn spec(&self, report: &VaultPath, block: &Block) -> Result<DataSpec, SourceError> {
        block.body.data_spec(&self.root.args(report))
    }

    /// Run one validated block: Reporter's own commands natively (no
    /// hledger), hledger's natively where core computes them and on hledger
    /// otherwise ([`run_found`]).
    pub fn run(&self, spec: &DataSpec, inputs: &Inputs) -> Result<DataTable, String> {
        match spec {
            DataSpec::Native(_) => self.native.run(spec, inputs).map_err(|e| e.to_string()),
            #[cfg(not(feature = "hledger"))]
            DataSpec::Hledger(_) => self.native.run(spec, inputs).map_err(|e| e.to_string()),
            #[cfg(feature = "hledger")]
            DataSpec::Hledger(_) => {
                let table = run_found(self.engine(), &self.native, spec, inputs);
                crate::shadow::compare(self.engine(), spec, inputs);
                table
            }
        }
    }
}

/// The shared "Match payments by" setting in this user's `ui-prefs.toml`,
/// which Ledgeline, the Invoicer and Reporter's app read too. The folder's
/// own `ledgeline.toml` wins over it ([`ReportRoot::set_receivable_matching`]).
/// Read from the file even where the app leaves preferences to the browser:
/// the CLI has no browser.
fn shared_matching(app_dirs: &AppDirs) -> Matching {
    static SCHEMA: Schema = Schema {
        specs: &[RECEIVABLE_MATCHING],
        pinnable: &[],
        per_ledger: &[],
        server_side: &[],
    };
    let current = ui_prefs::current(&ui_prefs::Context {
        schema: &SCHEMA,
        session: &UiPrefsSession::default(),
        global_file: app_dirs.config_file(ui_prefs::GLOBAL_FILE),
        ledger: LedgerSlot::NoLedger,
        ledger_id: None,
    });
    ui_prefs::receivable_matching(current.prefs())
}

/// Today in the local time zone, as hledger reads "today".
pub(crate) fn local_today() -> String {
    chrono::Local::now().date_naive().to_string()
}

#[cfg(feature = "hledger")]
fn find_engine(today: Option<&str>) -> Result<HledgerEngine, EngineError> {
    let engine = HledgerEngine::resolve(candidates())?;
    Ok(match today {
        Some(day) => engine.with_today(day),
        None => engine,
    })
}

#[cfg(not(feature = "hledger"))]
fn find_engine(_today: Option<&str>) -> Result<HledgerEngine, EngineError> {
    Err(EngineError::Hledger(
        ledgeline_core::hledger::HledgerError::Disabled,
    ))
}

/// Where to look for hledger before `$PATH` (which the resolver adds):
/// `$LEDGELINE_HLEDGER`, then the hledger beside this binary.
#[cfg(any(feature = "hledger", feature = "ai"))]
pub(crate) fn candidates() -> Vec<PathBuf> {
    std::env::var_os(HLEDGER_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain(sibling_hledger())
        .collect()
}

/// The report root for a report in `start` (canonical): the nearest folder
/// at or above it holding `ledgeline.toml`, `.mbr/` or `.git`, below the
/// home folder; else `start` itself.
///
/// Outside the home folder the climb is bounded too (security finding 13):
/// it never crosses onto another file system (a mount, a volume), never
/// takes the file system's root (`/`, `C:\`) itself, and never enters a
/// folder anyone may write to (`/tmp`), so a marker someone else left there
/// (`/tmp/.git`, `/ledgeline.toml`) can't make a far larger folder the
/// root. Under the home folder it is as it always was.
pub fn find_root(start: &Path) -> PathBuf {
    let home = std::env::home_dir();
    find_root_below(start, home.as_deref())
}

/// [`find_root`] with the home folder given.
fn find_root_below(start: &Path, home: Option<&Path>) -> PathBuf {
    let under_home = home.is_some_and(|home| start.starts_with(home) && start != home);
    let device = device_of(start);
    start
        .ancestors()
        .take_while(|dir| home != Some(*dir))
        .take_while(|dir| {
            under_home
                || (dir.parent().is_some() && device_of(dir) == device && !anyone_writes(dir))
        })
        .find(|dir| {
            dir.join("ledgeline.toml").is_file()
                || dir.join(".mbr").is_dir()
                || dir.join(".git").exists()
        })
        .unwrap_or(start)
        .to_path_buf()
}

/// The file system `dir` is on (Unix), or `None` (elsewhere, or unreadable;
/// then only the root bound applies).
#[cfg(unix)]
fn device_of(dir: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(dir).ok().map(|meta| meta.dev())
}

#[cfg(not(unix))]
fn device_of(_dir: &Path) -> Option<u64> {
    None
}

/// Whether anyone may create files in `dir` (Unix's other-write bit).
#[cfg(unix)]
fn anyone_writes(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(dir).is_ok_and(|meta| meta.permissions().mode() & 0o002 != 0)
}

#[cfg(not(unix))]
fn anyone_writes(_dir: &Path) -> bool {
    false
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn mkdir(dir: &Path) {
        std::fs::create_dir_all(dir).expect("mkdir");
    }

    // Security finding 13: outside the home folder the climb stops before a
    // folder anyone can write to and never takes `/`; under it, as before.
    #[test]
    fn the_root_climb_is_bounded_outside_home() {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical");
        let shared = base.join("shared");
        let reports = shared.join("project/reports");
        mkdir(&reports);
        mkdir(&shared.join(".git"));
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777)).expect("chmod");
        // Outside "home": the planted marker in the shared folder is ignored.
        let home = base.join("home");
        assert_eq!(find_root_below(&reports, Some(&home)), reports);
        // A marker of the project's own is still found.
        mkdir(&shared.join("project/.git"));
        assert_eq!(
            find_root_below(&reports, Some(&home)),
            shared.join("project")
        );
        // Under "home", the climb is as it was: the shared marker counts.
        std::fs::remove_dir(shared.join("project/.git")).expect("rm");
        assert_eq!(find_root_below(&reports, Some(&base)), shared);
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
}

/// The notice for files a report's journals read from outside the folder,
/// by their spellings from it, or `None` when there are none.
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

/// The 1-based file line of a block's source (its fence line, plus the
/// source's line in the body).
pub fn source_line(block: &Block) -> usize {
    block.line + block.body.source_line.max(1)
}

/// `report`'s block ids, for a message naming them.
pub fn block_ids(report: &Report) -> String {
    report
        .blocks
        .iter()
        .map(|b| b.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
