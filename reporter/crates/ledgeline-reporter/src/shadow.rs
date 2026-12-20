//! Shadow mode, for working on the native engine: in a debug build with
//! `LEDGELINE_REPORTER_SHADOW` set, every hledger block the native engine
//! computes runs on hledger too, and any difference between the two tables
//! is printed to stderr. Release builds never do this.

use reporter_core::engine::{EngineError, HledgerEngine};
use reporter_core::{DataSpec, Inputs};

/// The environment variable that turns shadow mode on.
const ENV: &str = "LEDGELINE_REPORTER_SHADOW";

/// Whether shadow mode is on.
fn enabled() -> bool {
    cfg!(debug_assertions) && std::env::var_os(ENV).is_some_and(|value| !value.is_empty())
}

/// In shadow mode, run `spec` on both engines and print what differs.
pub(crate) fn compare(
    engine: Result<&HledgerEngine, &EngineError>,
    spec: &DataSpec,
    inputs: &Inputs,
) {
    if !enabled() {
        return;
    }
    let (Ok(engine), DataSpec::Hledger(hledger)) = (engine, spec) else {
        return;
    };
    if let Some(differences) = engine.compare_engines(hledger, inputs)
        && !differences.is_empty()
    {
        eprintln!(
            "shadow: `{}`: the native engine and hledger differ:\n  {}",
            hledger.to_source_string(),
            differences.join("\n  ")
        );
    }
}
