//! [`HledgerEngine`]: report blocks run on the hledger binary,
//! desktop only, except those core computes natively.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use ledgeline_core::hledger::{Hledger, NO_CONF};

use super::{CacheKey, CacheStats, Engine, EngineError, Limiter, MAX_CONCURRENT, ResultCache};
use crate::native::NativeEngine;
use crate::root::Inputs;
use crate::spec::{DataSpec, HledgerSpec};
use crate::table::DataTable;

/// hledger's wall-clock budget per block.
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// The most bytes hledger may write to stdout (or stderr) for one block.
pub const MAX_OUTPUT_BYTES: usize = 8 << 20;

/// Runs blocks on one resolved hledger, at most [`MAX_CONCURRENT`] at once,
/// caching each result until a source file changes (or the day does).
#[derive(Debug)]
pub struct HledgerEngine {
    hledger: Hledger,
    limiter: Limiter,
    cache: ResultCache,
    native: NativeEngine,
}

impl HledgerEngine {
    /// An engine on `hledger`.
    #[must_use]
    pub fn new(hledger: Hledger) -> Self {
        Self {
            hledger,
            limiter: Limiter::new(MAX_CONCURRENT),
            cache: ResultCache::default(),
            native: NativeEngine::new(local_today),
        }
    }

    /// The same engine with Reporter's own commands computed as of `today`
    /// (`YYYY-MM-DD`; the CLI's `--today`).
    #[must_use]
    pub fn with_today(self, today: impl Into<String>) -> Self {
        Self {
            native: NativeEngine::fixed(today),
            ..self
        }
    }

    /// Find hledger: the first of `candidates` that runs, then `hledger` on
    /// `$PATH` (`Hledger::resolve`, which also applies the version floor).
    ///
    /// # Errors
    /// [`EngineError::Hledger`] when none can be used.
    pub fn resolve(candidates: impl IntoIterator<Item = PathBuf>) -> Result<Self, EngineError> {
        Hledger::resolve(candidates)
            .map(Self::new)
            .map_err(EngineError::Hledger)
    }

    /// The hledger it runs.
    #[must_use]
    pub fn hledger(&self) -> &Hledger {
        &self.hledger
    }

    /// The result cache's counters.
    #[must_use]
    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// `spec` on hledger alone, never natively: what the native engine is
    /// compared with ([`Self::compare_engines`]).
    ///
    /// # Errors
    /// As [`Engine::run`] on hledger.
    pub fn run_on_hledger(
        &self,
        spec: &HledgerSpec,
        inputs: &Inputs,
    ) -> Result<DataTable, EngineError> {
        let files = inputs.local_files().ok_or(EngineError::NoLocalFiles)?;
        let key = CacheKey {
            argv: runner_args(spec, files),
            sources: inputs.sources().to_vec(),
            today: chrono::Local::now().date_naive().to_string(),
        };
        if let Some(table) = self.cache.get(&key) {
            return Ok(table);
        }
        let (unchanged, output) = {
            let _permit = self.limiter.acquire();
            // Last thing before hledger reads the files: rules edited since
            // the pre-flight may hold a command by now.
            let unchanged = inputs
                .check_again()
                .map_err(|refused| EngineError::Command(refused.to_string()))?;
            let output = self
                .hledger
                .invoke(&key.argv)
                .current_dir(inputs.root())
                .max_output(MAX_OUTPUT_BYTES)
                .timeout(TIMEOUT)
                .run()
                .map_err(EngineError::Hledger)?;
            (unchanged, output)
        };
        if !output.success() {
            return Err(EngineError::failed(&output.stderr_lossy(), inputs));
        }
        let table = super::check_cells(DataTable::from_hledger_json(spec, &output.stdout)?)?
            .with_conversion(spec, inputs, &key.today);
        // The key names the files as they were.
        if unchanged {
            self.cache.insert(key, table.clone());
        }
        Ok(table)
    }
}

/// Run an hledger spec on `engine`, the hledger engine when one was found
/// (which computes natively what core can, see its [`Engine::run`]).
/// Without one, on `native` alone, so what core computes still works and a
/// block that needs hledger says what it needs and why hledger isn't there.
///
/// # Errors
/// The engine's error as text.
pub fn run_found(
    engine: Result<&HledgerEngine, &EngineError>,
    native: &NativeEngine,
    spec: &DataSpec,
    inputs: &Inputs,
) -> Result<DataTable, String> {
    match engine {
        Ok(engine) => engine.run(spec, inputs),
        Err(missing) => native.run(spec, inputs).map_err(|error| match error {
            needs @ EngineError::NeedsHledger { .. } => {
                EngineError::Command(format!("{needs}; {missing}"))
            }
            other => other,
        }),
    }
    .map_err(|error| error.to_string())
}

#[cfg(feature = "oracle")]
impl HledgerEngine {
    /// Both engines on `spec`, for comparing them by hand: `None` when the
    /// native engine doesn't compute it; else each difference between
    /// hledger's table and the native one under the oracle's rule
    /// ([`crate::table::compare::compare_tables`]), empty when they agree.
    /// An error on one side only is a difference; errors on both are not.
    #[must_use]
    pub fn compare_engines(&self, spec: &HledgerSpec, inputs: &Inputs) -> Option<Vec<String>> {
        let native = match self.native.run_hledger(spec, inputs) {
            Err(EngineError::NeedsHledger { .. }) => return None,
            other => other,
        };
        Some(match (self.run_on_hledger(spec, inputs), native) {
            (Ok(expected), Ok(actual)) => crate::table::compare::compare_tables(&expected, &actual)
                .iter()
                .map(ToString::to_string)
                .collect(),
            (Err(_), Err(_)) => Vec::new(),
            (Ok(_), Err(error)) => {
                vec![format!(
                    "the native engine failed where hledger answered: {error}"
                )]
            }
            (Err(error), Ok(_)) => {
                vec![format!(
                    "hledger failed where the native engine answered: {error}"
                )]
            }
        })
    }
}

/// Today in the local time zone, as hledger reads "today".
fn local_today() -> String {
    chrono::Local::now().date_naive().to_string()
}

/// The spec's argv without `--no-conf`: the runner puts that first on every
/// invocation itself, and `DataSpec::hledger_argv` writes it too so the
/// command a user copies is complete. Everything else
/// (`--pager=n --color=n -O json`, one `-f` per journal) is the spec's.
fn runner_args(spec: &HledgerSpec, files: &[PathBuf]) -> Vec<OsString> {
    spec.hledger_argv(files)
        .into_iter()
        .filter(|word| word != NO_CONF)
        .collect()
}

impl Engine for HledgerEngine {
    /// Reporter's own commands, natively. An hledger command natively too
    /// where core computes it ([`NativeEngine::run_hledger`]), which needs
    /// no process and no cache; anything else on hledger: what core doesn't
    /// compute yet, and any native error but a too-big table, so the user
    /// reads hledger's own message.
    fn run(&self, spec: &DataSpec, inputs: &Inputs) -> Result<DataTable, EngineError> {
        match spec {
            DataSpec::Hledger(spec) => match self.native.run_hledger(spec, inputs) {
                Ok(table) => Ok(table),
                Err(too_big @ EngineError::TooManyCells { .. }) => Err(too_big),
                Err(_) => self.run_on_hledger(spec, inputs),
            },
            DataSpec::Native(native) => self.native.run_native(native, inputs),
        }
    }
}
