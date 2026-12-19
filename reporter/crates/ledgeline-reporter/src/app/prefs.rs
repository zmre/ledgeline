//! Reporter's UI preferences: the same files, merge and
//! routing as Ledgeline's and the invoicer's ([`ledgeline_core::ui_prefs`]),
//! so the theme and scale are shared, plus a `[reporter]` group of its own.
//!
//! The open folder's `ledgeline.toml` is **read** (a hand-made `[ui]` pin
//! still wins) but never written: saves go to the global `ui-prefs.toml`
//! only (the slot is `NoLedger` when saving), so the app never creates or
//! edits a folder's `ledgeline.toml`.
//!
//! Per-folder keys (the quick-log favourites) are kept in the
//! global file under `[ledgers."<folder>"]`, keyed by the open folder's
//! path ([`core::Context::ledger_id`]), never in the folder.

use std::sync::Arc;

use ledgeline_core::ui_prefs::{
    self as core, EXTERNAL_EDITOR, EXTERNAL_EDITOR_COMMAND, Kind, LedgerSlot, Patch,
    RECEIVABLE_MATCHING, Schema, Spec, THEME, UI_SCALE, UiPrefsError, UiPrefsSession, WireUiPrefs,
};
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};

use super::AppState;

/// The e2e switch Ledgeline's harnesses use: any non-empty value leaves UI
/// preferences to the browser, so a run over a fixture writes no settings.
pub(crate) const IN_BROWSER_ENV: &str = "LEDGELINE_UI_PREFS_IN_BROWSER";

/// `reporter.snapshots`: when the app writes snapshots into a report.
/// Default `off`; a report's `snapshots:` frontmatter wins.
pub(crate) const SNAPSHOTS: Spec = Spec {
    key: "reporter.snapshots",
    kind: Kind::Choice {
        allowed: &["off", "on-save", "auto"],
        default: "off",
    },
};

/// `reporter.snapshot-images`: inline `data:` images or SVG files.
pub(crate) const SNAPSHOT_IMAGES: Spec = Spec {
    key: "reporter.snapshot-images",
    kind: Kind::Choice {
        allowed: &["inline", "files"],
        default: "inline",
    },
};

/// `autoSortJournal`: Ledgeline's "keep files in date order" setting, shared
/// through the global `ui-prefs.toml`.
pub(crate) const AUTO_SORT_JOURNAL: &str = "autoSortJournal";

/// `autoSync`: Ledgeline's automatic sync, which Reporter's Settings shows as
/// "Keep dashboards updated". The one global key, so turning it on in either
/// app turns it on in both; a folder's `ledgeline.toml` `[ui] autoSync` pin
/// still wins, and the wire's `localKeys` says so.
pub(crate) const AUTO_SYNC: &str = "autoSync";

/// `reporter.favourites`: the quick logger's pinned slots 1–5: a
/// tracker and its commodity, or a money pair (`from`) and its
/// commodity. Per folder, and read by the server (it builds the slots).
pub(crate) const FAVOURITES: Spec = Spec {
    key: "reporter.favourites",
    kind: Kind::Favourites { max: PINNED_SLOTS },
};

/// `reporter.lastReport`: the report viewed last in this folder, reopened
/// when the folder's `ledgeline.toml` says `remember-last-report = true`.
/// Per folder; the app checks it is still one of the folder's reports.
pub(crate) const LAST_REPORT: Spec = Spec {
    key: "reporter.lastReport",
    kind: Kind::FileId,
};

/// How many favourites are pinned (slots 1–5; 6–0 are recents).
pub(crate) const PINNED_SLOTS: usize = 5;

/// Reporter's preferences.
pub(crate) static SCHEMA: Schema = Schema {
    specs: &[
        THEME,
        UI_SCALE,
        SNAPSHOTS,
        SNAPSHOT_IMAGES,
        core::flag("reporter.sidebarOpen", true),
        // MERGE SEAM (track): Ledgeline's setting, read so Track's entries
        // keep a file date-ordered as Ledgeline's do.
        core::flag(AUTO_SORT_JOURNAL, false),
        // MERGE SEAM (sync): Ledgeline's setting, the "Keep dashboards
        // updated" toggle.
        core::flag(AUTO_SYNC, false),
        // MERGE SEAM (metrics): the quick logger's favourites, per folder.
        FAVOURITES,
        LAST_REPORT,
        // Ledgeline's and the invoicer's: how `aging` and `balances` match
        // unlinked payments when the folder's `[reporter] aging-match`
        // doesn't say.
        RECEIVABLE_MATCHING,
        // Ledgeline's and the invoicer's: the external editor "Edit
        // markdown" opens instead of the source view. Global only.
        EXTERNAL_EDITOR,
        EXTERNAL_EDITOR_COMMAND,
    ],
    pinnable: &[],
    per_ledger: &[FAVOURITES.key, LAST_REPORT.key],
    // The last report is kept by the server too, so the e2e harness's
    // in-memory session (`IN_BROWSER_ENV`) remembers it like the file would.
    server_side: &[FAVOURITES.key, LAST_REPORT.key],
};

/// The session [`IN_BROWSER_ENV`] asks for.
pub(crate) fn session_from_env() -> UiPrefsSession {
    if std::env::var_os(IN_BROWSER_ENV).is_some_and(|v| !v.is_empty()) {
        UiPrefsSession::browser()
    } else {
        UiPrefsSession::default()
    }
}

/// One operation's view of `state`. `read_ledger`: whether the open folder's
/// `ledgeline.toml` is read (never when saving: see the module docs). The
/// folder keys the per-folder values either way.
fn with_context<T>(
    state: &AppState,
    read_ledger: bool,
    f: impl FnOnce(&core::Context<'_>) -> T,
) -> T {
    let folder = state.folder();
    let ledger_id = folder
        .as_deref()
        .map(|folder| folder.root().display().to_string());
    let ledger = match folder.as_deref() {
        Some(folder) if read_ledger => {
            let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(folder.root()));
            LedgerSlot::beside(vault, &VaultPath::root())
        }
        _ => LedgerSlot::NoLedger,
    };
    let ctx = core::Context {
        schema: &SCHEMA,
        session: state.ui_prefs(),
        global_file: state.app_dirs().config_file(core::GLOBAL_FILE),
        ledger,
        ledger_id,
    };
    f(&ctx)
}

/// The shared `receivableMatching` preference (the global file; a books
/// folder's own pin is read by the pre-flight from its `ledgeline.toml`).
pub(crate) fn receivable_matching(
    state: &AppState,
) -> ledgeline_core::accrual::receivables::Matching {
    core::receivable_matching(with_context(state, false, core::current).prefs())
}

/// The effective preferences. Reads only.
pub(crate) fn current(state: &AppState) -> WireUiPrefs {
    with_context(state, true, core::current)
}

/// Save `patch` to the global file; answers the effective values after.
pub(crate) fn apply(state: &AppState, patch: &Patch) -> Result<WireUiPrefs, UiPrefsError> {
    with_context(state, false, |ctx| core::apply(ctx, patch))?;
    Ok(current(state))
}

/// The theme id the pages are told to use now.
pub(crate) fn theme(state: &AppState) -> String {
    current(state)
        .prefs()
        .get("theme")
        .and_then(|v| v.as_str())
        .unwrap_or("default")
        .to_string()
}

/// The theme and scale for the window's first paint.
#[cfg(any(feature = "gui", test))]
pub(crate) fn boot_appearance(state: &AppState) -> core::BootAppearance {
    with_context(state, true, core::boot_appearance)
}
