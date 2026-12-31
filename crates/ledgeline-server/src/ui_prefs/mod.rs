//! Ledgeline's UI preferences, bound to the server's state.
//!
//! The data model — the files, the merge, where a save goes, the trust model
//! and the theme pin — is [`ledgeline_core::ui_prefs`]'s, shared with every
//! app built on the shell. This module is only Ledgeline's binding of it:
//! [`ledgeline::SCHEMA`](prefs::ledgeline::SCHEMA) as the schema, the
//! [`AppState`]'s session, config folder and open ledger as the
//! [`Context`](prefs::Context), the core error mapped onto [`AppError`], and
//! the typed readers Ledgeline's background workers poll.

use ledgeline_core::ui_prefs::{self as prefs, LedgerSlot, Schema, UiPrefsError};
use serde_json::Value as Json;
use std::path::Path;

pub(crate) use prefs::ledgeline::{
    AUTO_PRICE_KEYS, AUTO_RECOGNIZE_KEYS, SYNC_APPROVED, SYNC_DISMISSED, SYNC_KEYS,
};
pub use prefs::{BootAppearance, Patch, Pin, UiPrefsSession, WireUiPrefs};

use crate::AppState;
use crate::error::AppError;

/// Ledgeline's preferences.
pub(crate) const SCHEMA: &Schema = &prefs::ledgeline::SCHEMA;

/// Env switch for browser storage: the session keeps nothing in files. Any
/// non-empty value turns it on.
pub const UI_PREFS_IN_BROWSER_ENV: &str = "LEDGELINE_UI_PREFS_IN_BROWSER";

impl From<UiPrefsError> for AppError {
    fn from(error: UiPrefsError) -> Self {
        match error {
            UiPrefsError::BadRequest(message) => Self::BadRequest(message),
            UiPrefsError::Conflict(message) => Self::Conflict(message),
            UiPrefsError::Internal(message) => Self::Internal(message),
        }
    }
}

/// One operation's view of `state`: Ledgeline's schema, the session, the
/// config folder's `ui-prefs.toml` and the open journal's `ledgeline.toml`.
fn context(state: &AppState) -> prefs::Context<'_> {
    let location = state.snapshot().storage();
    let ledger = location
        .as_deref()
        .map_or(LedgerSlot::NoLedger, |location| {
            LedgerSlot::beside(location.vault().clone(), &location.root_dir())
        });
    prefs::Context {
        schema: SCHEMA,
        session: state.ui_prefs(),
        global_file: state.app_dirs().config_file(prefs::GLOBAL_FILE),
        ledger,
        // The main journal's key in its vault: its absolute path on the
        // desktop. Only ever a TOML table name, never sent to the client.
        ledger_id: location
            .as_deref()
            .map(|location| location.key(location.main()).to_string_lossy().into_owned()),
    }
}

/// [`context`] for what is in the user's words, from the books: protected ones
/// keep a `ui-prefs.toml` of their own for it ([`AppState::book_dirs`]).
fn context_in_books(state: &AppState) -> prefs::Context<'_> {
    let dirs = state.book_dirs();
    let context = context(state);
    prefs::Context {
        global_file: dirs.state_file(prefs::GLOBAL_FILE),
        ledger_id: context
            .ledger_id
            .as_deref()
            .map(|id| dirs.key_of(Path::new(id)).to_string_lossy().into_owned()),
        ..context
    }
}

/// What `ui-prefs.toml` keys the open books' own settings by, or `None` with
/// none open ([`prefs::Context::ledger_id`]). Never sent to a client.
pub(crate) fn ledger_id(state: &AppState) -> Option<String> {
    context(state).ledger_id
}

/// The effective preferences for `state`'s current journal. Reads only.
pub(crate) fn current(state: &AppState) -> WireUiPrefs {
    prefs::current(&context(state))
}

/// Save `patch` and answer with the effective values ([`prefs::apply`]).
pub(crate) fn apply(state: &AppState, patch: &Patch) -> Result<WireUiPrefs, AppError> {
    Ok(prefs::apply(&context(state), patch)?)
}

/// Pin or unpin one key for the open ledger ([`prefs::pin`]).
pub(crate) fn pin(state: &AppState, pin: Pin) -> Result<WireUiPrefs, AppError> {
    Ok(prefs::pin(&context(state), pin)?)
}

/// The open ledger's `ledgeline.toml` as text ([`prefs::ledger_text`]).
pub(crate) fn ledger_text(state: &AppState) -> Result<Option<String>, AppError> {
    Ok(prefs::ledger_text(&context(state))?)
}

/// Rewrite the open ledger's `ledgeline.toml` with `edit`, creating it under
/// bank sync's header when missing ([`prefs::edit_ledger_text`]).
pub(crate) fn edit_ledger_text(
    state: &AppState,
    edit: impl Fn(&str) -> Result<String, AppError>,
) -> Result<(), AppError> {
    prefs::edit_ledger_text(&context(state), prefs::ledgeline::LEDGER_SYNC_HEADER, edit)
}

/// The effective theme and scale for `state`'s current journal, for the
/// desktop app's first paint. Reads only, like [`current`].
pub fn boot_appearance(state: &AppState) -> BootAppearance {
    prefs::boot_appearance(&context(state))
}

/// The automatic price updater's two settings, effective for `state`'s
/// current journal (the ledger's `ledgeline.toml` over `ui-prefs.toml` over
/// the defaults, like every other key). Reads only, like [`current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AutoPricePrefs {
    pub(crate) enabled: bool,
    /// Already clamped to `0..=52` by the spec.
    pub(crate) weeks: u32,
}

/// See [`AutoPricePrefs`]. In browser mode — the e2e and live-contract
/// harnesses — this is the default, off, so those never reach the network.
pub(crate) fn auto_price_prefs(state: &AppState) -> AutoPricePrefs {
    let wire = current(state);
    AutoPricePrefs {
        enabled: wire
            .prefs()
            .get("autoPrices")
            .and_then(Json::as_bool)
            .unwrap_or(false),
        weeks: wire
            .prefs()
            .get("autoPricesWeeks")
            .and_then(Json::as_u64)
            .and_then(|weeks| u32::try_from(weeks).ok())
            .unwrap_or(0),
    }
}

/// The currencies whose exchange rates the price updates also fetch
/// (`exchangeRates`), as the books write them, effective for `state`'s
/// current journal. Empty by default, and in browser mode. The list is no
/// consent on its own: only Update prices and `autoPrices` ever fetch.
pub(crate) fn exchange_rates(state: &AppState) -> Vec<String> {
    current(state)
        .prefs()
        .get(prefs::ledgeline::EXCHANGE_RATES)
        .and_then(Json::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Json::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the user said yes to sending held tickers to Yahoo for the
/// Holdings pie's classifications (`holdingsLookups = "on"`). Global only, so
/// a ledger's `ledgeline.toml` can't say yes; off in browser mode.
pub(crate) fn holdings_lookups(state: &AppState) -> bool {
    current(state)
        .prefs()
        .get("holdingsLookups")
        .and_then(Json::as_str)
        == Some("on")
}

/// Whether the user checked "intraday values" on Holdings
/// (`intradayQuotes`), which lets `POST /api/prices/intraday` ask Yahoo.
/// Global only; off in browser mode.
pub(crate) fn intraday_quotes(state: &AppState) -> bool {
    current(state)
        .prefs()
        .get("intradayQuotes")
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// The `returnIncomeAccounts` setting, effective for `state`'s
/// current journal: which income accounts' credits are return on the
/// holdings they buy. Reads only, like [`current`].
pub(crate) fn return_income(state: &AppState) -> ledgeline_core::holdings::ReturnIncome {
    current(state)
        .prefs()
        .get("returnIncomeAccounts")
        .and_then(Json::as_array)
        .map(|names| {
            ledgeline_core::holdings::ReturnIncome::new(names.iter().filter_map(Json::as_str))
        })
        .unwrap_or_default()
}

/// Bank sync's settings, effective for `state`'s current journal
/// ([`sync_settings`]). In browser mode — the e2e and live-contract harnesses
/// — these are the defaults, so auto-sync is off and nothing reaches the
/// network unasked.
pub(crate) use ledgeline_sync::runner::SyncSettings;

/// Whether `autoRecognize` is on for `state`'s journal. Off in
/// browser mode, like every background writer.
pub(crate) fn auto_recognize(state: &AppState) -> bool {
    current(state)
        .prefs()
        .get("autoRecognize")
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// Whether `autoSortJournal` is on for `state`'s journal: re-sort a file by
/// date after an import or an assistant proposal adds to it.
pub(crate) fn auto_sort_journal(state: &AppState) -> bool {
    current(state)
        .prefs()
        .get("autoSortJournal")
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// Which engine imports prefer (the hidden global `engine` key): the native
/// one unless it says `hledger`.
pub(crate) fn import_engine(state: &AppState) -> ledgeline_core::import::engine::EnginePreference {
    ledgeline_core::import::engine::EnginePreference::from_pref(
        current(state)
            .prefs()
            .get(ledgeline_core::import::engine::ENGINE_PREF)
            .and_then(Json::as_str),
    )
}

/// How an import writes an entry balanced by two commodities
/// (`importExplicitCosts`, on by default).
pub(crate) fn implied_costs(state: &AppState) -> ledgeline_core::import::engine::ImpliedCosts {
    ledgeline_core::import::engine::ImpliedCosts::from_pref(
        current(state)
            .prefs()
            .get(ledgeline_core::import::engine::EXPLICIT_COSTS_PREF)
            .and_then(Json::as_bool),
    )
}

/// See [`SyncSettings`].
pub(crate) fn sync_settings(state: &AppState) -> SyncSettings {
    SyncSettings::from_prefs(current(state).prefs())
}

/// The global `ui-prefs.toml` as text, `None` when there is none
/// ([`prefs::global_text`]). For what no schema describes: the assistant's
/// `[ai]` profiles.
#[cfg(feature = "ai")]
pub(crate) fn global_text(state: &AppState) -> Result<Option<String>, AppError> {
    Ok(prefs::global_text(&context(state))?)
}

/// Rewrite the global `ui-prefs.toml` with `edit` ([`prefs::edit_global_text`]).
#[cfg(feature = "ai")]
pub(crate) fn edit_global_text(
    state: &AppState,
    edit: impl Fn(&str) -> Result<String, AppError>,
) -> Result<(), AppError> {
    prefs::edit_global_text(&context(state), edit)
}

/// The `ui-prefs.toml` that names things in the open books, `None` when there
/// is none, and what it keys these books by: the global one, or for protected
/// books the one inside them. For the Custom report's choice.
pub(crate) fn books_text(state: &AppState) -> Result<Option<(String, String)>, AppError> {
    let context = context_in_books(state);
    let text = prefs::global_text(&context)?;
    Ok(text.zip(context.ledger_id))
}

/// Rewrite the file of [`books_text`] with `edit`, which is given its text and
/// what it keys these books by.
pub(crate) fn edit_books_text(
    state: &AppState,
    edit: impl Fn(&str, &str) -> Result<String, AppError>,
) -> Result<(), AppError> {
    let context = context_in_books(state);
    let ledger = context
        .ledger_id
        .clone()
        .ok_or_else(|| AppError::Conflict("open a journal first".to_string()))?;
    prefs::edit_global_text(&context, |text| edit(text, &ledger))
}
