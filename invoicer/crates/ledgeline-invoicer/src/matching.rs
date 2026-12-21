//! The invoicer's UI preferences schema, and the payment matcher's
//! effective settings from it, for the CLI and
//! the app alike.
//!
//! The matcher's three keys are Ledgeline's (`settlementLookbackDays`,
//! `settlementToleranceBps`, `settlementLeadDays`), read the way Ledgeline
//! reads them: the books' `ledgeline.toml [ui]` when it pins one, else the
//! shared `ui-prefs.toml`, else the default. So `apply-payment` lists the
//! same deposits the app does, and both agree with Ledgeline.
//!
//! The invoicer shows and sets only the lookback and the lead. The tolerance
//! stays in the schema, and pinnable, because the file is shared and
//! Ledgeline writes it; the invoicer's matcher (`apply::candidates`) offers a
//! short deposit as a part payment whatever it is.

use invoicer_core::session::Session;
use ledgeline_core::accrual::receivables::Matching;
use ledgeline_core::accrual::settle::SettleSettings;
use ledgeline_core::ui_prefs::{
    self as core, CHECK_FOR_UPDATES, EXTERNAL_EDITOR, EXTERNAL_EDITOR_COMMAND, Kind, LedgerSlot,
    RECEIVABLE_MATCHING, SETTLEMENT_LEAD_DAYS, SETTLEMENT_LOOKBACK_DAYS, SETTLEMENT_TOLERANCE_BPS,
    SKIPPED_UPDATE_VERSION, Schema, Spec, THEME, TIME_LONG_RUNNING, TIME_OTHER, TIME_PERSON,
    TIME_PINNED, TIME_RUNNING_SHOWS, TIME_STEP, TIME_WEEKLY_TARGET, UI_SCALE, UiPrefsSession, flag,
};
use ledgeline_core::vault::{Vault, VaultPath};
use ledgeline_shell::AppDirs;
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
pub(crate) static SCHEMA: Schema = Schema {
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

/// Ledgeline Timer's activation key, `ctrl+alt+cmd+t` when none is saved.
/// The Timer parses it; this only bounds it.
const TIMER_HOTKEY: Spec = Spec {
    key: "timer.hotkey",
    kind: Kind::FileId,
};

/// Where the books' `ledgeline.toml` is, and how `ui-prefs.toml` keys the
/// books' own values: beside the main journal `main` in `vault`.
pub(crate) fn ledger_of(vault: &Arc<dyn Vault>, main: &VaultPath) -> (LedgerSlot, String) {
    (
        LedgerSlot::beside(Arc::clone(vault), &main.parent().unwrap_or_default()),
        vault.key(main).to_string_lossy().into_owned(),
    )
}

/// The matcher's effective settings for the books `session` has open, read
/// from the files (never browser mode: the CLI has no browser).
pub(crate) fn settle_settings(app_dirs: &AppDirs, session: &Session) -> SettleSettings {
    let (ledger, ledger_id) = ledger_of(&session.shared_vault(), session.main());
    let prefs = UiPrefsSession::default();
    let ctx = core::Context {
        schema: &SCHEMA,
        session: &prefs,
        global_file: app_dirs.config_file(core::GLOBAL_FILE),
        ledger,
        ledger_id: Some(ledger_id),
    };
    core::settle_settings(core::current(&ctx).prefs())
}

/// How the books' unlinked payments are matched to invoices
/// (`receivableMatching`) for the books `session` has open, read as
/// [`settle_settings`] reads its keys.
pub(crate) fn receivable_matching(app_dirs: &AppDirs, session: &Session) -> Matching {
    receivable_matching_in(app_dirs, session, &UiPrefsSession::default())
}

/// [`receivable_matching`] through `prefs` (the app's own session: browser
/// mode reads the defaults, as every preference does there).
pub(crate) fn receivable_matching_in(
    app_dirs: &AppDirs,
    session: &Session,
    prefs: &UiPrefsSession,
) -> Matching {
    let (ledger, ledger_id) = ledger_of(&session.shared_vault(), session.main());
    let ctx = core::Context {
        schema: &SCHEMA,
        session: prefs,
        global_file: app_dirs.config_file(core::GLOBAL_FILE),
        ledger,
        ledger_id: Some(ledger_id),
    };
    core::receivable_matching(core::current(&ctx).prefs())
}
