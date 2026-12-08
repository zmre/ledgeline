//! Reporter's UI preferences (plan 57 §4.1): the same files, merge and
//! routing as Ledgeline's and the invoicer's ([`ledgeline_core::ui_prefs`]),
//! so the theme and scale are shared, plus a `[reporter]` group of its own.
//!
//! The open folder's `ledgeline.toml` is **read** (a hand-made `[ui]` pin
//! still wins) but never written: saves go to the global `ui-prefs.toml`
//! only (the slot is `NoLedger` when saving), so the app never creates or
//! edits a folder's `ledgeline.toml`.

use std::sync::Arc;

use ledgeline_core::ui_prefs::{
    self as core, Kind, LedgerSlot, Patch, Schema, Spec, THEME, UI_SCALE, UiPrefsError,
    UiPrefsSession, WireUiPrefs,
};
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};

use super::AppState;

/// The e2e switch Ledgeline's harnesses use: any non-empty value leaves UI
/// preferences to the browser, so a run over a fixture writes no settings.
pub(crate) const IN_BROWSER_ENV: &str = "LEDGELINE_UI_PREFS_IN_BROWSER";

/// `reporter.snapshots`: when the app writes snapshots into a report (§5).
/// Default `off`; a report's `snapshots:` frontmatter wins.
pub(crate) const SNAPSHOTS: Spec = Spec {
    key: "reporter.snapshots",
    kind: Kind::Choice {
        allowed: &["off", "on-save", "auto"],
        default: "off",
    },
};

/// `reporter.snapshot-images`: inline `data:` images or SVG files (N7).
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

/// Reporter's preferences.
pub(crate) static SCHEMA: Schema = Schema {
    specs: &[
        THEME,
        UI_SCALE,
        SNAPSHOTS,
        SNAPSHOT_IMAGES,
        core::flag("reporter.sidebarOpen", true),
        // MERGE SEAM (track): Ledgeline's setting, read so Track's entries
        // keep a file date-ordered as Ledgeline's do (plan 57 §6).
        core::flag(AUTO_SORT_JOURNAL, false),
    ],
    pinnable: &[],
    per_ledger: &[],
    server_side: &[],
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
/// `ledgeline.toml` is read (never when saving: see the module docs).
fn with_context<T>(
    state: &AppState,
    read_ledger: bool,
    f: impl FnOnce(&core::Context<'_>) -> T,
) -> T {
    let folder = state.folder();
    let (ledger, ledger_id) = match folder.as_deref() {
        Some(folder) if read_ledger => {
            let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(folder.root()));
            (
                LedgerSlot::beside(vault, &VaultPath::root()),
                Some(folder.root().display().to_string()),
            )
        }
        _ => (LedgerSlot::NoLedger, None),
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
