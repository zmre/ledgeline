//! The Invoicer's UI preferences schema, and how a set of books keys its own
//! values in the shared `ui-prefs.toml`: one definition for the app, its
//! command line and Ledgeline Timer, so all three read and write the same
//! keys the same way ([`ledgeline_core::ui_prefs`] is the engine).

use ledgeline_core::ui_prefs::{
    CHECK_FOR_UPDATES, Context, EXTERNAL_EDITOR, EXTERNAL_EDITOR_COMMAND, Kind, LedgerSlot,
    RECEIVABLE_MATCHING, SETTLEMENT_LEAD_DAYS, SETTLEMENT_LOOKBACK_DAYS, SETTLEMENT_TOLERANCE_BPS,
    SKIPPED_UPDATE_VERSION, Schema, Spec, THEME, TIME_LONG_RUNNING, TIME_OTHER, TIME_PERSON,
    TIME_PINNED, TIME_RUNNING_SHOWS, TIME_STEP, TIME_WEEKLY_TARGET, UI_SCALE, UiPrefsSession, flag,
};
use ledgeline_core::vault::{Vault, VaultPath};
use std::path::PathBuf;
use std::sync::Arc;

/// The invoicer's preferences: the theme and scale, the matcher's
/// three keys and `receivableMatching`, all shared with Ledgeline and all
/// pinnable; and the time
/// tracker's `[time]`, the invoicer's own, whose pins and
/// slot 0 are kept per ledger (account names belong to one ledger). And the
/// SPA's own view state: whether the sidebar's Library section is open
/// (`sidebarLibraryOpen`, closed by default), and whether the round timer
/// button shows (`timerButton`, on by default; this computer's choice, never
/// pinned to the books), and the answer to "Keep the timer in the menu
/// bar?" (`menuBarTimer`). Ledgeline Timer's own `[timer]` (its books, its
/// activation key, the direct keys, the toast), this computer's, read and
/// written by the Timer through the same schema. And the update check's two keys,
/// shared with Ledgeline, so one answer covers both apps, and the external
/// editor's two, shared with Ledgeline and Reporter.
pub static SCHEMA: Schema = Schema {
    specs: &[
        THEME,
        UI_SCALE,
        SETTLEMENT_LOOKBACK_DAYS,
        SETTLEMENT_TOLERANCE_BPS,
        SETTLEMENT_LEAD_DAYS,
        RECEIVABLE_MATCHING,
        TIME_PERSON,
        TIME_PINNED,
        TIME_OTHER,
        TIME_STEP,
        TIME_LONG_RUNNING,
        TIME_WEEKLY_TARGET,
        TIME_RUNNING_SHOWS,
        flag("sidebarLibraryOpen", false),
        flag("timerButton", true),
        MENU_BAR_TIMER,
        TIMER_BOOKS,
        TIMER_HOTKEY,
        flag("timer.direct-keys", false),
        flag("timer.toast", true),
        CHECK_FOR_UPDATES,
        SKIPPED_UPDATE_VERSION,
        EXTERNAL_EDITOR,
        EXTERNAL_EDITOR_COMMAND,
    ],
    pinnable: &[
        "theme",
        "uiScale",
        "settlementLookbackDays",
        "settlementToleranceBps",
        "settlementLeadDays",
        "receivableMatching",
    ],
    per_ledger: &["time.pinned", "time.other"],
    // The time routes read these themselves, so they must hold in browser
    // storage too (e2e, a browser on `--server`).
    server_side: &[
        "time.person",
        "time.pinned",
        "time.other",
        "time.step",
        "time.long-running",
        "time.weekly-target",
    ],
};

/// The Invoicer's "Keep the timer in the menu bar?" (macOS): `ask` until
/// answered, `on` once the Timer was opened from it, `off` for "No thanks".
const MENU_BAR_TIMER: Spec = Spec {
    key: "menuBarTimer",
    kind: Kind::Choice {
        allowed: &["ask", "on", "off"],
        default: "ask",
    },
};

/// Ledgeline Timer's books: the main journal's absolute path, or none until
/// the Invoicer first opens the Timer (it hands over its own books).
const TIMER_BOOKS: Spec = Spec {
    key: "timer.books",
    kind: Kind::FileId,
};

/// Ledgeline Timer's activation key, [`TIMER_HOTKEY_DEFAULT`] when none is
/// saved. The Timer parses it; this only bounds it.
const TIMER_HOTKEY: Spec = Spec {
    key: "timer.hotkey",
    kind: Kind::FileId,
};

/// Ledgeline Timer's activation key when `timer.hotkey` is unset.
pub const TIMER_HOTKEY_DEFAULT: &str = "ctrl+alt+cmd+t";

/// Ledgeline Timer's books (`timer.books`) in effective preferences
/// ([`ledgeline_core::ui_prefs::WireUiPrefs::prefs`]): trimmed, and `None`
/// when unset or blank. What the Invoicer and the Timer both go by.
#[must_use]
pub fn timer_books(prefs: &serde_json::Value) -> Option<String> {
    prefs["timer"]["books"]
        .as_str()
        .map(str::trim)
        .filter(|books| !books.is_empty())
        .map(str::to_string)
}

/// The answer to "Keep the timer in the menu bar?" (`menuBarTimer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuBarTimer {
    /// Not answered yet.
    Ask,
    /// Yes: the Invoicer's window starts the Timer when it isn't running.
    On,
    /// No thanks.
    Off,
}

/// `menuBarTimer` in effective preferences
/// ([`ledgeline_core::ui_prefs::WireUiPrefs::prefs`]): [`MenuBarTimer::Ask`]
/// unless it is `on` or `off`.
#[must_use]
pub fn menu_bar_timer(prefs: &serde_json::Value) -> MenuBarTimer {
    match prefs["menuBarTimer"].as_str() {
        Some("on") => MenuBarTimer::On,
        Some("off") => MenuBarTimer::Off,
        _ => MenuBarTimer::Ask,
    }
}

/// Where the books' `ledgeline.toml` is, and how `ui-prefs.toml` keys the
/// books' own values: beside the main journal `main` in `vault`, keyed by
/// the main journal's key in the vault (its absolute path on the desktop).
#[must_use]
pub fn ledger_of(vault: &Arc<dyn Vault>, main: &VaultPath) -> (LedgerSlot, String) {
    (
        LedgerSlot::beside(Arc::clone(vault), &main.parent().unwrap_or_default()),
        ledger_id(&**vault, main),
    )
}

/// What `ui-prefs.toml` (and the tracker's last stop) keys the books whose
/// main journal is `main` by: its key in `vault`, as text.
#[must_use]
pub fn ledger_id(vault: &dyn Vault, main: &VaultPath) -> String {
    vault.key(main).to_string_lossy().into_owned()
}

/// The context that reads and saves the invoicer's preferences for the books
/// whose main journal is `main`, from the files: `global_file` (the shared
/// `ui-prefs.toml`) and the books' own `ledgeline.toml`. The command line's
/// and the Timer's view of the books' pins and slot 0; the app builds its own
/// from its session (which may be the browser's).
#[must_use]
pub fn books_context<'a>(
    session: &'a UiPrefsSession,
    global_file: Option<PathBuf>,
    vault: &Arc<dyn Vault>,
    main: &VaultPath,
) -> Context<'a> {
    let (ledger, ledger_id) = ledger_of(vault, main);
    Context {
        schema: &SCHEMA,
        session,
        global_file,
        ledger,
        ledger_id: Some(ledger_id),
    }
}

/// The context for this computer's own keys (Ledgeline Timer's `[timer]`,
/// and its `time.running-shows`): `global_file` only, so they are never read
/// from or written to a books folder's `ledgeline.toml`.
#[must_use]
pub fn global_context(session: &UiPrefsSession, global_file: Option<PathBuf>) -> Context<'_> {
    Context {
        schema: &SCHEMA,
        session,
        global_file,
        ledger: LedgerSlot::NoLedger,
        ledger_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_timer_books_read_trimmed_and_blank_is_none() {
        let books = |value| timer_books(&json!({ "timer": { "books": value } }));
        assert_eq!(
            books(json!("  /books/main.journal \n")),
            Some("/books/main.journal".to_string())
        );
        assert_eq!(books(json!("   ")), None);
        assert_eq!(books(json!(null)), None);
        assert_eq!(timer_books(&json!({})), None);
    }

    #[test]
    fn the_menu_bar_timer_is_asked_about_until_it_is_on_or_off() {
        let answer = |value| menu_bar_timer(&json!({ "menuBarTimer": value }));
        assert_eq!(answer(json!("on")), MenuBarTimer::On);
        assert_eq!(answer(json!("off")), MenuBarTimer::Off);
        assert_eq!(answer(json!("ask")), MenuBarTimer::Ask);
        assert_eq!(answer(json!("On")), MenuBarTimer::Ask);
        assert_eq!(answer(json!(true)), MenuBarTimer::Ask);
        assert_eq!(menu_bar_timer(&json!({})), MenuBarTimer::Ask);
    }
}
