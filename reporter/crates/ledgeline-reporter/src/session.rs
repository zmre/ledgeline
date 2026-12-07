//! What `query` and `check` share: the root, a lazily found hledger, and
//! running one report's blocks.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use ledgeline_core::hledger::sibling_hledger;
use ledgeline_core::vault::VaultPath;
use reporter_core::engine::{Engine, EngineError, HledgerEngine};
use reporter_core::{Block, DataSpec, DataTable, Inputs, NativeEngine, ReportRoot, SourceError};

/// The environment variable naming the hledger to run, as in Ledgeline.
const HLEDGER_ENV: &str = "LEDGELINE_HLEDGER";

/// A root and, when first needed, its engine.
pub struct Session {
    root: ReportRoot,
    dir: PathBuf,
    engine: OnceCell<Result<HledgerEngine, EngineError>>,
    /// Reporter's own commands: no hledger needed.
    native: NativeEngine,
}

impl Session {
    /// A session over the folder `dir` (canonical).
    pub fn new(dir: PathBuf) -> Self {
        Self {
            root: ReportRoot::local(&dir),
            dir,
            engine: OnceCell::new(),
            native: NativeEngine::new(local_today),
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
            .get_or_init(|| HledgerEngine::resolve(candidates()))
            .as_ref()
    }

    /// Validate one block's source.
    pub fn spec(&self, report: &VaultPath, block: &Block) -> Result<DataSpec, SourceError> {
        block.body.data_spec(&self.root.args(report))
    }

    /// Run one validated block: Reporter's own commands natively (no
    /// hledger), hledger's on hledger.
    pub fn run(&self, spec: &DataSpec, inputs: &Inputs) -> Result<DataTable, String> {
        match spec {
            DataSpec::Native(_) => self.native.run(spec, inputs),
            DataSpec::Hledger(_) => self
                .engine()
                .map_err(ToString::to_string)?
                .run(spec, inputs),
        }
        .map_err(|e| e.to_string())
    }
}

/// Today in the local time zone, as hledger reads "today".
fn local_today() -> String {
    chrono::Local::now().date_naive().to_string()
}

fn candidates() -> Vec<PathBuf> {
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
pub fn find_root(start: &Path) -> PathBuf {
    let home = std::env::home_dir();
    start
        .ancestors()
        .take_while(|dir| home.as_deref() != Some(*dir))
        .find(|dir| {
            dir.join("ledgeline.toml").is_file()
                || dir.join(".mbr").is_dir()
                || dir.join(".git").exists()
        })
        .unwrap_or(start)
        .to_path_buf()
}

/// The notice for files a report's journals read from outside the folder,
/// by their spellings from it (plan 57 §1), or `None` when there are none.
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
