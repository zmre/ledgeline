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
use ledgeline_core::ui_prefs::{self as core, UiPrefsSession};
use ledgeline_shell::AppDirs;

/// The invoicer's preferences schema, shared with Ledgeline Timer:
/// [`invoicer_core::prefs`].
pub(crate) use invoicer_core::prefs::SCHEMA;

/// The matcher's effective settings for the books `session` has open, read
/// from the files (never browser mode: the CLI has no browser).
pub(crate) fn settle_settings(app_dirs: &AppDirs, session: &Session) -> SettleSettings {
    let prefs = UiPrefsSession::default();
    let ctx = books_context(app_dirs, session, &prefs);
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
    let ctx = books_context(app_dirs, session, prefs);
    core::receivable_matching(core::current(&ctx).prefs())
}

/// The preferences of the books `session` has open, through `prefs`.
fn books_context<'a>(
    app_dirs: &AppDirs,
    session: &Session,
    prefs: &'a UiPrefsSession,
) -> core::Context<'a> {
    invoicer_core::prefs::books_context(
        prefs,
        app_dirs.config_file(core::GLOBAL_FILE),
        &session.shared_vault(),
        session.main(),
    )
}
