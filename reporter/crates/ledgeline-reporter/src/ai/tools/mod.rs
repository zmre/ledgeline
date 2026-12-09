//! The tools Reporter offers (plan 57 §8): the shared book tools, and its
//! own.
//!
//! | Tool | Tier | What it does |
//! | --- | --- | --- |
//! | `list_trackers` | read | the trackers: kind, unit, source, entries, goals |
//! | `list_reports` | read | the folder's reports and their blocks (ids, sources) |
//! | `run_source` | read | one block source through the §3 validator and the engine |
//! | `suggest_account_setup` | read | missing types, declarations and tracker tags, with ready edits |
//! | `propose_block` | propose | add or change one block of a report |
//! | `propose_report` | propose | a new report file |
//! | `propose_entries` | propose | tracker entries, written by Track's own writers |
//!
//! Left out of the shared catalog: `hledger` (the only path to hledger is
//! the validator, §3) and `ledgeline_report` (Ledgeline's own routes).
//! `propose_changes` and `revise_proposal` are the variants with
//! `set_account_tag`.

pub(crate) mod propose;
pub(crate) mod read;
pub(crate) mod setup;

use std::sync::Arc;

use ledgeline_assistant::tools::{self, Tool};

use crate::app::AppState;

/// The shared tools Reporter doesn't offer, and why.
const LEFT_OUT: &[&str] = &[
    // A raw hledger argv from the model; run_source is the one way in.
    "hledger",
    // Runs hledger straight from the model's arguments, past the validator,
    // the pre-flight and the caps; run_source covers the same totals.
    "totals",
    // Reads Ledgeline's `/api/reports/*`, which Reporter doesn't serve.
    "ledgeline_report",
    // Replaced by the variants with `set_account_tag`.
    "propose_changes",
    "revise_proposal",
];

/// Every tool, before the tier filter.
pub(crate) fn catalog(state: &AppState) -> Vec<Arc<dyn Tool>> {
    let mut all: Vec<Arc<dyn Tool>> = tools::catalog()
        .into_iter()
        .filter(|tool| !LEFT_OUT.contains(&tool.name()))
        .collect();
    all.extend(tools::proposal_tools_with_account_tags());
    all.extend([
        Arc::new(read::ListTrackers) as Arc<dyn Tool>,
        Arc::new(read::ListReports(state.clone())),
        Arc::new(read::RunSource(state.clone())),
        Arc::new(setup::SuggestAccountSetup),
        Arc::new(propose::ProposeBlock(state.clone())),
        Arc::new(propose::ProposeReport(state.clone())),
        Arc::new(propose::ProposeEntries),
    ]);
    all
}

/// Run `work` on the blocking pool.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, tools::ToolError> + Send + 'static,
) -> Result<T, tools::ToolError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| tools::ToolError("the tool failed".to_string()))?
}

/// Today in the local time zone, `YYYY-MM-DD`.
pub(crate) fn today() -> String {
    crate::app::blocks::local_today()
}
