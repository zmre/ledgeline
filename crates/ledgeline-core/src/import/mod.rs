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

pub mod audit;
pub mod audit_rows;
pub mod details;
pub mod engine;
pub mod error;
pub mod handles;
pub mod headless;
pub mod host;
pub mod lookalikes;
pub mod pipeline;
pub mod register_sums;
pub mod review;
pub mod sources;
pub mod stage;
pub mod statement;

pub use error::{ImportError, TOOL_OUTPUT_LINES, editing_disabled, tool_output_tail};
pub use handles::{
    MAX_ID_BYTES, MAX_ID_COMPONENTS, ends_with_suffix, quoted, resolve_rules, unresolved,
    validate_relative_id,
};
pub use headless::{
    DedupState, HeadlessCommit, HeadlessImport, HeadlessPreview, MAX_SEEN_BYTES, MAX_UPLOAD_BYTES,
    latest_name, seen_name,
};
pub use host::{
    Books, EditorGuard, ImportHost, ReviewView, SPREADSHEETS_UNSUPPORTED, SpreadsheetReader, bound,
    set_statuses,
};
