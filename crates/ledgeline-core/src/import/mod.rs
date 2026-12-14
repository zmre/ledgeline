//! The headless statement import: stage a CSV, dry-run it through `hledger
//! import`, and commit it, exactly as Ledgeline's import screen does.
//!
//! One pipeline for every host. Ledgeline's server wraps it in its
//! `/api/import*` routes and `ledgeline import`; bank sync's runner
//! (`ledgeline-sync`) calls it directly for synced and watched statements, in
//! Ledgeline or in Reporter. What only an app can supply (the open books, the
//! editor and its publish, where hledger is, the preferences) comes through
//! [`ImportHost`].
//!
//! Running hledger needs this crate's `process` feature; without it (the iOS
//! build) every step that would run it answers that this build cannot.

pub mod error;

pub use error::{ImportError, TOOL_OUTPUT_LINES, editing_disabled, tool_output_tail};
