//! Everything both apps need to run `hledger` and read what it says (plan 57
//! R1): one runner, one argument validator, one JSON decoder.
//!
//! - The runner — [`Hledger`], [`Invocation`], [`Output`], [`HledgerError`] —
//!   is the only code that spawns hledger. Its invariants (argv only, a
//!   timeout, separate streams, no inherited stdin, `--no-conf`, a scrubbed
//!   environment, an optional output cap) are documented in `process.rs`. It
//!   always compiles; it only *runs* anything with the `process` feature,
//!   which the iOS build leaves off.
//! - [`args`] — the checks an argument taken from untrusted input must pass
//!   before it can reach hledger's command line (the assistant's tool
//!   arguments today, Reporter's report blocks next). Pure, so iOS-safe.
//! - [`json`] — typed, exact decoding of hledger's `-O json` reports: amounts
//!   from `decimalMantissa`/`decimalPlaces`, never `floatingPoint`. Pure.

pub mod args;
pub mod json;
mod process;

pub use process::{
    DEFAULT_TIMEOUT, ENV_ALLOWLIST, Hledger, HledgerError, Invocation, MIN_HLEDGER, NO_CONF,
    Output, Version, WINDOWS_ENV_ALLOWLIST, check_executable, probe_answers_like_hledger,
    sibling_hledger,
};
