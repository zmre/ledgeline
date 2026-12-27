//! The HTTP surface for **stock price updates** — the Holdings tab's "Update
//! prices" button. A Rust port of the user's own
//! `update-prices.sh`/`get-historical-prices.sh` scripts, generalized so it
//! works with any hledger journal rather than one specific file layout.
//!
//! Two routes:
//!
//! - `GET /api/prices/status` — which currently-held symbols need a quote,
//!   which file each one's next price goes to, which journal file(s) already
//!   hold `P` directives, and what the automatic updater (`auto_prices`) last
//!   did.
//! - `POST /api/prices/update` — fetch every currently-held symbol's latest
//!   close from Yahoo Finance and write it to that symbol's file.
//!
//! # Where each price goes
//!
//! Per commodity, not per update ([`route`]):
//!
//! 1. **The file it is already priced in.** Of the writable files holding `P`
//!    directives for it, the one with the most recent such directive
//!    ([`price_files::homes`] has the tie-breaks).
//! 2. **Its own `prices/<SYM>.prices`**, when the journal already reads that
//!    layout — an `include` whose glob picks up a new file there (hledger 2's
//!    `get` keeps prices this way).
//! 3. **Otherwise the default**: the file the caller named, else the file
//!    holding the most `P` directives. A journal with no `P` directive at all
//!    gets the `prices/` layout created for it: one file per symbol and a
//!    single `include prices/*.prices` at the end of the main journal. The
//!    automatic updater never makes that first decision (see `auto_prices`).
//!
//! # Why this is its own route family and not part of `reports_api`
//!
//! `/api/prices/status` is a read of a computed report, same as everything in
//! `reports_api`. The update is a write into the user's journal, carrying the
//! same safety apparatus that implies: `journals::targets`-resolved handles, a
//! `Fingerprint` and identity pin (a vault `Revision`) per file closing the
//! write's TOCTOU window, a reparse-and-verify of the combined result before
//! anything is written, and every pin checked before any file is written
//! ([`ledgeline_core::edit::write_files_pinned`], the accounts editor's bulk
//! save). The model is `budget_api`, which solves the same problem for `~`
//! budget rules.
//!
//! # What's new here versus every other write path in this crate
//!
//! Every other write (`budget_api`, `alias_api`, `import_api`, `rules_api`)
//! turns a client's REQUEST into a journal edit. This one turns a NETWORK
//! response into one — the only place this codebase makes an outbound HTTP
//! call. `POST /api/prices/update` is therefore three phases, not one:
//!
//! 1. **Plan** (blocking pool, same as every other report/write handler here):
//!    work out which symbols are currently held (via
//!    `ledgeline_core::holdings::compute_holdings`, the same engine the Stocks
//!    tab itself renders from), what Yahoo ticker each one maps to (the
//!    journal's `; yahoo:TICKER` commodity tag, else the hledger symbol
//!    itself), route each to its file, and read every file it names.
//! 2. **Fetch** (native async, NOT on the blocking pool — `compute`'s
//!    `spawn_blocking` closure cannot `.await`): one bounded-concurrency fan-out
//!    over [`crate::yahoo::PriceFeed`].
//! 3. **Apply** (blocking pool again): fold the fetched quotes into each file's
//!    text, skipping any symbol that already has a `P` line for the fetched
//!    date, reparse-and-verify, and write. Each price is written in the
//!    journal's commodity for the currency Yahoo quoted it in
//!    ([`PriceCurrencies`]), so SAP.DE's euros are never written as dollars.
//!
//! The write mutex ([`AppState::import_writes`]) is held across all three
//! phases — including the `.await` in phase 2 — which is exactly what makes it
//! a `tokio::sync::Mutex` rather than a `std::sync::Mutex`, same reasoning as
//! `AppState`'s own doc comment gives for that field.
//!
//! The automatic updater (`auto_prices`) writes through the same
//! [`plan_update_with`] and [`apply_update`], which is why phase 3 takes a LIST of
//! closes per symbol: the button fetches one (the latest), the updater may
//! bring back the latest plus a close for each week it backfills.
//!
//! # Exchange rates
//!
//! The currencies ticked in `exchangeRates` ride the same three phases as
//! securities ([`crate::fx_rates`]): each is a [`WirePriceSymbol`] whose
//! [`rate`](WirePriceSymbol::rate) names the pair, looked up as Yahoo's
//! `EURUSD=X`, written in the books' own commodity for its other side, and
//! routed by the same rules (a new file is named by the currency's code,
//! `prices/EUR.prices`). The button prices each ticked currency held or used
//! at the latest close; `GET /api/prices/status` lists the books' currencies
//! for Settings.
//!
//! # No absolute path is ever echoed
//!
//! Same rule as everywhere else in this crate. Errors quote the caller's own
//! `journalId` or a file's handle; a whole-journal parse failure is reported
//! without the diagnostic text, because `ParseError::Located` names the file it
//! was reading and that name is not the caller's to have.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::response::Response;
use futures::stream::{self, StreamExt};
use ledgeline_core::decimal::MAX_PARSE_PLACES;
use ledgeline_core::edit::{EditError, render_amount, render_commodity, write_files_pinned};
use ledgeline_core::holdings::{
    CurrencyCodes, HoldingsScope, QuoteCurrency, ScopeMode, compute_holdings, quote_currency,
};
use ledgeline_core::model::{Amount, AmountStyle, Commodity, CommodityAlias, Journal};
use ledgeline_core::parse::split_price_line;
use ledgeline_core::reports::PriceDb;
use ledgeline_core::time::book::{Coverage, coverage, relative_to};
use ledgeline_core::vault::{Revision, VaultPath};
use ledgeline_core::{Dec, journals};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use crate::AppState;
use crate::auto_prices::{WireAutoStatus, latest_rate_close, now_seconds};
use crate::edit_api::{infer_style, json_body};
use crate::error::{AppError, editing_disabled};
use crate::fx_rates::{RatePair, book_rates};
use crate::location::JournalLocation;
use crate::price_files::{self, PRICES_DIR, PRICES_EXT, PRICES_INCLUDE};
use crate::reports_api::{WireDec, compute, today_utc};
use crate::security::no_store_json as no_store;
use crate::tickers::{Tickers, Verdict, judge};
use crate::yahoo::{ChartReply, FetchedPrice, Instrument, YahooError};

/// How many symbols are fetched from Yahoo Finance at once. Bounded so a large
/// portfolio does not open dozens of simultaneous connections; small enough
/// that a typical portfolio (a few dozen symbols at most) still finishes in
/// one or two round trips' worth of wall-clock time.
const FETCH_CONCURRENCY: usize = 5;

/// Longest accepted `journalId`, in bytes, and how many components it may
/// have. The same numbers `budget_api`, `import_api`, `rules_api` and
/// `alias_api` use, for the same reason: a handle longer than the platform's
/// own limit cannot name a file that exists.
const MAX_ID_BYTES: usize = 1024;
/// See [`MAX_ID_BYTES`].
const MAX_ID_COMPONENTS: usize = 9;

/// How many `-N` suffixes [`route`] tries for a new prices file whose name is
/// taken before giving up on it.
const MAX_NAME_ATTEMPTS: usize = 100;

/// How many entries of `prices/` are looked at to tell whether it already
/// holds prices files ([`Layout::dir`]).
const MAX_DIR_ENTRIES: usize = 10_000;

/// How many significant digits a fetched price keeps.
///
/// Yahoo's chart JSON encodes a close as an `f64`, and printing one back out
/// (`FetchedPrice` is built from it in `yahoo.rs`) routinely yields something
/// like `366.8500061035` for what is, to every human involved, `366.85` — a
/// binary-float artifact, not ten meaningful digits. Six significant digits
/// discard that tail while keeping what a price actually says: a stablecoin's
/// `0.99874`, a penny stock's `0.0412`, a meme token's `0.00000358`. Rounding
/// to the base currency's own two decimals instead — what this did before —
/// wrote USDT as `$1.00` and a sub-cent token as `$0.00`, valuing the holding
/// at nothing. See [`fetched_quantity`].
const SIGNIFICANT_DIGITS: u32 = 6;

/// The most fractional digits a fetched price is written with: hledger's own
/// parse limit ([`MAX_PARSE_PLACES`]), so the journal never holds a digit
/// hledger would round away on reading it back.
const MAX_FETCHED_QUOTE_PLACES: u32 = MAX_PARSE_PLACES;

// ===========================================================================
// Wire types
// ===========================================================================

/// `GET /api/prices/status`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePricesStatus {
    /// `false` means no journal is bound to an editor, so the button is
    /// disabled and the page says why.
    editable: bool,
    /// The Stocks tab's base: the currency a coin's Yahoo pair is in
    /// (`BTC-USD`). A price is recorded in the journal's commodity for the
    /// currency Yahoo says it is in ([`PriceCurrencies`]).
    quote_commodity: String,
    /// Every currently-held symbol a quote will be fetched for.
    symbols: Vec<WirePriceSymbol>,
    /// Where each symbol's next price goes, for every symbol that has
    /// somewhere to go ([`route`] with [`Fallback::Default`], what the button
    /// sends). Empty means an update has nowhere to write.
    routes: Vec<WirePriceRoute>,
    /// Every file that already holds prices, most first; in a journal with
    /// none, the files a first price could go to.
    files: Vec<WirePricesFile>,
    /// The automatic updater: whether it is on for this ledger, and what it
    /// last did — for the quiet "Prices auto-updated 2 h ago" line.
    auto: WireAutoStatus,
    /// The books' most-used currency, which an exchange rate is priced in
    /// unless the books already price that currency another way. `None` for
    /// books with fewer than two currencies.
    rates_in: Option<String>,
    /// The books' other currencies, most used first: what Settings → Prices
    /// offers exchange rates for ([`crate::fx_rates`]). Empty for books with
    /// one currency.
    rates: Vec<WireRate>,
}

/// One of the books' currencies other than `ratesIn`.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireRate {
    /// The currency, as the books write it (`€`).
    commodity: String,
    /// Its ISO code (`EUR`), when Ledgeline knows it.
    code: Option<String>,
    /// The effective `exchangeRates` setting names it.
    ticked: bool,
    /// What its `P` lines price, and what in: `€` and `$` for
    /// `P DATE € $1.08`. `None` with a `note`.
    from: Option<String>,
    to: Option<String>,
    /// The Yahoo Finance ticker its rate is looked up as (`EURUSD=X`).
    yahoo_ticker: Option<String>,
    /// The last date on or before today it was held or used: today while an
    /// asset or liability account holds it. `None`: never.
    last_held: Option<String>,
    /// Held or used on or after the latest completed close, so Update prices
    /// fetches its rate when it is ticked.
    due: bool,
    /// The file its next rate goes to, whether or not it exists yet.
    journal_id: Option<String>,
    /// That file does not exist yet; the update creates it.
    create: bool,
    /// Why no rate can be fetched for it.
    note: Option<String>,
}

/// Where one symbol's next price goes.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePriceRoute {
    symbol: String,
    /// The file's handle (`prices/AAPL.prices`), whether or not it exists yet.
    journal_id: String,
    /// The file does not exist yet; the update creates it.
    create: bool,
}

/// One symbol that will be priced, resolved by [`crate::tickers::Tickers`].
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePriceSymbol {
    /// The hledger commodity symbol.
    pub(crate) symbol: String,
    /// The ticker it will be looked up as on Yahoo Finance: the commodity's
    /// `yahoo:` tag; else, for a commodity tagged as a coin, the base
    /// currency's pair (`BTC-USD`); else the symbol itself.
    pub(crate) yahoo_ticker: String,
    /// Tagged `type: crypto` / `assetclass: crypto`.
    #[serde(skip)]
    pub(crate) crypto: bool,
    /// The ticker came from a `yahoo:` tag.
    #[serde(skip)]
    pub(crate) explicit: bool,
    /// The coin's pair in the base currency (`BTC-USD`), for advice.
    #[serde(skip)]
    pub(crate) coin_pair: String,
    /// Why the ticker is not what the user might expect, when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
    /// An exchange rate rather than a security: `symbol` is the currency a
    /// `P` line prices, and this says what in ([`crate::fx_rates`]).
    #[serde(skip)]
    pub(crate) rate: Option<RatePair>,
}

impl WirePriceSymbol {
    /// The exchange rate `pair`, priced as `P DATE from …`.
    pub(crate) fn rate(from: &Commodity, pair: RatePair) -> Self {
        Self {
            symbol: from.0.clone(),
            yahoo_ticker: pair.ticker(),
            crypto: false,
            explicit: false,
            coin_pair: String::new(),
            note: None,
            rate: Some(pair),
        }
    }

    /// The price series one fetch adds to: a security's symbol, whatever
    /// ticker it is looked up as, or an exchange rate's commodity and
    /// ticker, since two rates can price one commodity (`P $ €…` from
    /// `USDEUR=X` and `P $ £…` from `USDGBP=X`).
    pub(crate) fn series(&self) -> (&str, Option<&str>) {
        let ticker = self.rate.as_ref().map(|_| self.yahoo_ticker.as_str());
        (&self.symbol, ticker)
    }

    /// An untagged stock looked up as itself.
    #[cfg(test)]
    pub(crate) fn plain(symbol: &str) -> Self {
        Self {
            symbol: symbol.to_string(),
            yahoo_ticker: symbol.to_string(),
            crypto: false,
            explicit: false,
            coin_pair: format!("{symbol}-USD"),
            note: None,
            rate: None,
        }
    }
}

/// One file that holds, or could hold, prices.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePricesFile {
    /// The file's handle: its path relative to the include root, forward
    /// slashes. Never an absolute path.
    journal_id: String,
    /// The file's own name, for display.
    label: String,
    /// A regular file inside the include root; `false` means this file can be
    /// listed but not written to.
    writable: bool,
    /// How many `P` directives this file currently holds.
    price_count: usize,
}

/// `POST /api/prices/update`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireUpdateRequest {
    /// Where a symbol with no prices of its own goes when the journal does not
    /// keep a `prices/` directory — one of [`WirePricesStatus`]'s `files`.
    /// Omitted: the default ([`Fallback::Default`]).
    #[serde(default)]
    journal_id: Option<String>,
}

/// `POST /api/prices/update` — what happened, per file and per symbol.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireUpdateResponse {
    /// Every file a price went to (or was already in), as it is now.
    files: Vec<WirePricesFile>,
    pub(crate) results: Vec<WirePriceResult>,
    /// The `include` line appended to the main journal, verbatim, when this
    /// update created the `prices/` layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    included_as: Option<String>,
}

/// One symbol's outcome — the structured equivalent of what the bash scripts
/// printed to stderr per symbol.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WirePriceResult {
    symbol: String,
    yahoo_ticker: String,
    pub(crate) outcome: Outcome,
    /// The file the price was written to (`updated`) or already found in
    /// (`duplicate`).
    #[serde(skip_serializing_if = "Option::is_none")]
    journal_id: Option<String>,
    /// The fetched date, present for `updated` and `duplicate`.
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    /// The fetched price, present for `updated` and `duplicate`.
    #[serde(skip_serializing_if = "Option::is_none")]
    price: Option<WireDec>,
    /// The commodity `price` is in, present with it: the journal's own
    /// commodity for the currency Yahoo quoted it in (`€` for EUR), else
    /// that currency's ISO code ([`PriceCurrencies`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    commodity: Option<String>,
    /// What Yahoo says it priced (`Bitcoin USD`), when it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// An exchange rate, not a security's price: `symbol` in `commodity`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    rate: bool,
    /// Something the user should know about this symbol's price: it was
    /// priced as something that is not the coin its symbol suggests, it was
    /// refused for that reason, or its ticker could not be chosen as asked
    /// ([`crate::tickers::judge`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) warning: Option<String>,
}

/// What happened to one symbol.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Outcome {
    /// A new `P` line was fetched and appended.
    Updated,
    /// A `P` line for the fetched date already existed; nothing was written.
    Duplicate,
    /// Yahoo Finance had no usable quote for this ticker.
    NotFound,
    /// The request to Yahoo Finance itself failed (network, decode, shape).
    FetchError,
    /// Yahoo's answer can't be recorded as asked, so nothing was written:
    /// an instrument that is not what the commodity is tagged as (a
    /// coin-tagged commodity answered by an ETF), a rate in the wrong
    /// currency, or a price that doesn't say its currency
    /// ([`PriceCurrencies`]). `warning` says which.
    Refused,
}

// ===========================================================================
// Handlers
// ===========================================================================

/// `GET /api/prices/status`.
pub(crate) async fn status(State(state): State<AppState>) -> Result<Response, AppError> {
    let editable = state.editing_enabled();
    let Json(body) = compute(move || prices_status(&state, editable)).await?;
    Ok(no_store(body))
}

/// `POST /api/prices/update` — fetch and write. See the module docs for why
/// this is three phases rather than one `compute()` call.
pub(crate) async fn update(
    State(state): State<AppState>,
    payload: Result<Json<WireUpdateRequest>, JsonRejection>,
) -> Result<Response, AppError> {
    let request = json_body(payload)?;
    if let Some(id) = &request.journal_id {
        validate_journal_id(id)?;
    }
    if !state.editing_enabled() {
        return Err(editing_disabled());
    }
    // The journal write mutex, shared with budget/import/alias writes: all can
    // name the same file. Held across the fetch phase's `.await`, which is why
    // it is a tokio mutex.
    let guard = state.clone();
    let _write = guard.import_writes().lock().await;

    let plan_state = state.clone();
    let Json(plan) = compute(move || {
        let fallback = request
            .journal_id
            .as_deref()
            .map_or(Fallback::Default, Fallback::Chosen);
        // The ticked exchange rates ride on this press too.
        let rates = rates_due(
            &plan_state.snapshot().journal,
            &crate::ui_prefs::exchange_rates(&plan_state),
            &today_utc(),
            now_seconds(),
        )?;
        let plan = plan_update_with(&plan_state, fallback, rates)?;
        if plan.routes.is_empty() {
            return Err(AppError::BadRequest(
                "no journal file can hold a price update".to_string(),
            ));
        }
        Ok(plan)
    })
    .await?;

    let source = Arc::clone(state.price_source());
    let quotes = state.quotes_arc();
    let fetched: Vec<FetchOutcome> = stream::iter(plan.symbols.clone())
        .map(|symbol| {
            let (source, quotes) = (Arc::clone(&source), Arc::clone(&quotes));
            let as_of = plan.as_of.clone();
            async move {
                let result = source
                    .latest_close_and_quote(&symbol.yahoo_ticker, &as_of)
                    .await
                    .map(|reply| {
                        // The reply's market quote refreshes the intraday
                        // cache for free, unless the guard refuses what it
                        // priced. Memory only, and never for a rate, which
                        // values nothing held.
                        if symbol.rate.is_none() {
                            quotes.record_reply(
                                &symbol,
                                reply.quote,
                                reply.instrument.clone(),
                                now_seconds(),
                            );
                        }
                        ChartReply {
                            data: reply.data.into_iter().collect(),
                            quote: None,
                            instrument: reply.instrument,
                            currency: reply.currency,
                        }
                    });
                FetchOutcome::from_reply(symbol, result)
            }
        })
        .buffer_unordered(FETCH_CONCURRENCY)
        .collect()
        .await;

    let write_state = state.clone();
    let Json(body) = compute(move || apply_update(&write_state, plan, fetched)).await?;
    Ok(no_store(body))
}

// ===========================================================================
// Reading: which symbols need a quote, and where prices already live
// ===========================================================================

/// `GET /api/prices/status`'s whole body.
fn prices_status(state: &AppState, editable: bool) -> Result<WirePricesStatus, AppError> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;
    let as_of = today_utc();
    let (symbols, quote) = symbols_to_price(journal, &as_of)?;
    let book = book_rates(journal, &as_of)?;
    let rate_symbols: Vec<WirePriceSymbol> = book
        .candidates
        .iter()
        .filter_map(|candidate| candidate.symbol.as_ref().ok().cloned())
        .collect();

    // A journal with no backing file has no files to offer.
    let location = snapshot.storage();
    let tally = price_counts(journal);
    let files: Vec<WirePricesFile> = location
        .as_ref()
        .map(|location| {
            candidate_targets(location, journal)
                .iter()
                .map(|target| wire_file(location, journal, target, &tally))
                .collect()
        })
        .unwrap_or_default();
    // Stocks and rates together, so a new file's name is never given twice.
    let everything: Vec<WirePriceSymbol> = symbols.iter().chain(&rate_symbols).cloned().collect();
    let routing = location
        .as_ref()
        .map(|location| route(location, journal, &everything, Fallback::Default))
        .transpose()?;
    let rate_close = latest_rate_close(now_seconds());
    let ticked = crate::ui_prefs::exchange_rates(state);
    let rates = book
        .candidates
        .iter()
        .map(|candidate| {
            let symbol = candidate.symbol.as_ref().ok();
            let destination = symbol.and_then(|symbol| {
                routing
                    .as_ref()
                    .and_then(|routing| routing.routes.get(&symbol.symbol))
            });
            WireRate {
                commodity: candidate.commodity.0.clone(),
                code: candidate.iso.clone(),
                ticked: ticked.contains(&candidate.commodity.0),
                from: symbol.map(|symbol| symbol.symbol.clone()),
                to: symbol
                    .and_then(|symbol| symbol.rate.as_ref())
                    .map(|pair| pair.to.0.clone()),
                yahoo_ticker: symbol.map(|symbol| symbol.yahoo_ticker.clone()),
                last_held: candidate.last_held.clone(),
                due: symbol.is_some()
                    && candidate
                        .last_held
                        .as_deref()
                        .is_some_and(|last| last >= rate_close.as_str()),
                journal_id: destination.map(|destination| destination.id().to_string()),
                create: destination.is_some_and(Destination::is_new),
                note: candidate.symbol.as_ref().err().cloned(),
            }
        })
        .collect();
    let routes = routing
        .map(|routing| {
            symbols
                .iter()
                .filter_map(|symbol| {
                    routing
                        .routes
                        .get(&symbol.symbol)
                        .map(|destination| WirePriceRoute {
                            symbol: symbol.symbol.clone(),
                            journal_id: destination.id().to_string(),
                            create: destination.is_new(),
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    let auto = state
        .auto_prices()
        .wire_status(crate::ui_prefs::auto_price_prefs(state).enabled);

    Ok(WirePricesStatus {
        editable,
        quote_commodity: quote.0,
        symbols,
        routes,
        files,
        auto,
        rates_in: book.base.map(|base| base.0),
        rates,
    })
}

/// The ticked exchange rates Update prices fetches now, from `journal` as of
/// `today` at `now` (Unix seconds): each one held or used on or after the
/// latest completed close ([`latest_rate_close`]), as a stock must be held
/// for the button to price it. The automatic updates also backfill the weeks
/// before ([`crate::auto_prices`]).
pub(crate) fn rates_due(
    journal: &Journal,
    ticked: &[String],
    today: &str,
    now: i64,
) -> Result<Vec<WirePriceSymbol>, AppError> {
    if ticked.is_empty() {
        return Ok(Vec::new());
    }
    let close = latest_rate_close(now);
    Ok(book_rates(journal, today)?
        .fetchable(ticked)
        .filter(|(_, _, last_held)| *last_held >= close.as_str())
        .map(|(_, symbol, _)| symbol.clone())
        .collect())
}

/// Every currently-held stock symbol (from the same engine the Stocks tab
/// renders from) with its resolved Yahoo ticker, plus the Holdings base: the
/// currency a coin's pair is looked up in, and one a price may be written in
/// ([`PriceCurrencies`]).
///
/// Deliberately unscoped and always "as of today" — a price update is a
/// journal-wide fact, not something an account filter or a historical as-of
/// date should narrow.
pub(crate) fn symbols_to_price(
    journal: &Journal,
    as_of: &str,
) -> Result<(Vec<WirePriceSymbol>, Commodity), AppError> {
    let scope = HoldingsScope {
        accounts: BTreeSet::new(),
        mode: ScopeMode::Include,
        as_of: as_of.to_string(),
        gain_since: None,
        value_in: None,
        selection: Default::default(),
        return_income: Default::default(),
    };
    let report = compute_holdings(
        &journal.transactions,
        &journal.prices,
        &journal.accounts,
        &journal.commodity_tags,
        &scope,
    )?;
    let quote = Commodity(report.base.clone());
    let tickers = Tickers::with_base(journal, &report.base);
    let symbols = report
        .holdings
        .iter()
        .map(|holding| tickers.resolve(&holding.symbol))
        .collect();
    Ok((symbols, quote))
}

/// How many `P` directives each source file holds, keyed by resolved path.
fn price_counts(journal: &Journal) -> HashMap<&FsPath, usize> {
    journal
        .prices
        .iter()
        .fold(HashMap::new(), |mut tally, price| {
            *tally.entry(price.source_file()).or_insert(0) += 1;
            tally
        })
}

fn wire_file(
    location: &JournalLocation,
    journal: &Journal,
    target: &journals::JournalTarget,
    tally: &HashMap<&FsPath, usize>,
) -> WirePricesFile {
    let price_count = journal_path(location, journal, &target.id)
        .and_then(|path| tally.get(location.key(&path).as_path()).copied())
        .unwrap_or(0);
    WirePricesFile {
        journal_id: target.id.clone(),
        label: target.label.clone(),
        writable: target.writable,
        price_count,
    }
}

/// Every journal file that could hold prices, best first — and, its first
/// writable entry, the default home for a symbol with no prices of its own
/// in a journal that keeps no `prices/` directory.
///
/// **Every file that already holds a `P` directive**, ranked by how many —
/// that is the whole answer for a journal that already prices things, and it
/// needs no guessing: [`PriceDirective::source_file`] records which file each
/// one came from.
///
/// **When none does**, the fallback is the same one `budget_api::budget_lines`
/// uses for its first goal: every writable file the parse read that holds no
/// transactions, else the root journal — a pure directive file is offered,
/// and a genuinely-empty journal still has somewhere for its first price to
/// go.
///
/// [`PriceDirective::source_file`]: ledgeline_core::model::PriceDirective::source_file
fn candidate_targets(
    location: &JournalLocation,
    journal: &Journal,
) -> Vec<journals::JournalTarget> {
    let targets = location.targets(journal);
    let tally = price_counts(journal);
    let counted: Vec<(journals::JournalTarget, usize)> = targets
        .iter()
        .cloned()
        .map(|target| {
            let count = journal_path(location, journal, &target.id)
                .and_then(|path| tally.get(location.key(&path).as_path()).copied())
                .unwrap_or(0);
            (target, count)
        })
        .collect();

    let mut priced: Vec<(journals::JournalTarget, usize)> = counted
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .collect();
    if !priced.is_empty() {
        // Stable sort desc by price count; `targets()` already handed these to
        // us in a deterministic order, so ties keep it.
        priced.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        return priced.into_iter().map(|(target, _)| target).collect();
    }

    let empty: Vec<journals::JournalTarget> = targets
        .iter()
        .filter(|target| target.txn_count == 0 && target.writable)
        .cloned()
        .collect();
    if !empty.is_empty() {
        return empty;
    }
    targets
        .into_iter()
        .filter(|target| target.is_root)
        .collect()
}

// ===========================================================================
// Routing: which file each symbol's prices go to
// ===========================================================================

/// Where a symbol with no prices of its own goes, when the journal does not
/// already read a `prices/` directory that would pick up a file for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fallback<'a> {
    /// The button, naming a file (`journalId`).
    Chosen(&'a str),
    /// The button, naming none: the file holding the most `P` directives; in
    /// a journal with none at all, the `prices/` layout, created for it (the
    /// click is the user's say-so). Where that cannot be created, the
    /// [`candidate_targets`] fallback (a transaction-free file, else the main
    /// journal).
    Default,
    /// The automatic updater: the file holding the most `P` directives, and
    /// nothing at all in a journal with none — a background task never
    /// decides where a journal's first price goes.
    Auto,
}

/// Where one symbol's prices go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Destination {
    /// A file the journal already reads.
    Existing { id: String, path: VaultPath },
    /// `prices/<name>`, created by the write.
    New { id: String, path: VaultPath },
}

impl Destination {
    fn id(&self) -> &str {
        match self {
            Self::Existing { id, .. } | Self::New { id, .. } => id,
        }
    }

    fn path(&self) -> &VaultPath {
        match self {
            Self::Existing { path, .. } | Self::New { path, .. } => path,
        }
    }

    fn is_new(&self) -> bool {
        matches!(self, Self::New { .. })
    }
}

/// Every symbol's [`Destination`].
#[derive(Debug)]
pub(crate) struct Routing {
    /// By symbol. A symbol with nowhere to go is absent.
    pub(crate) routes: HashMap<String, Destination>,
    /// Creating a new file also means appending [`PRICES_INCLUDE`] to the
    /// main journal: the journal has no `include` that would read it.
    pub(crate) include: bool,
}

/// What the `prices/` directory beside the main journal is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirState {
    /// Nothing there yet.
    Missing,
    /// A directory holding no `*.prices` file.
    Empty,
    /// A directory already holding `*.prices` files.
    Holding,
    /// Something that is not a directory (a file, a symlink): never written
    /// into.
    Blocked,
}

/// The `prices/` layout as the journal stands: what the directory is, and
/// every `include` line that might read a file in it. Read once, and only
/// when some symbol has no prices of its own.
struct Layout {
    dir: VaultPath,
    state: DirState,
    /// `(the including file, its include lines)` for every source file in the
    /// folder, `comment` blocks left out.
    includes: Vec<(VaultPath, String)>,
}

impl Layout {
    fn read(location: &JournalLocation, journal: &Journal) -> Option<Self> {
        let dir = location.root_dir().child(PRICES_DIR).ok()?;
        let vault = location.vault();
        let state = match vault.stat(&dir) {
            Ok(None) => DirState::Missing,
            Ok(Some(entry)) if entry.is_dir() => {
                let holding = vault
                    .list_dir(&dir, Some(MAX_DIR_ENTRIES))
                    .map(|entries| {
                        entries.iter().any(|entry| {
                            entry
                                .name()
                                .strip_suffix(PRICES_EXT)
                                .is_some_and(|stem| stem.ends_with('.'))
                        })
                    })
                    .unwrap_or(true);
                if holding {
                    DirState::Holding
                } else {
                    DirState::Empty
                }
            }
            _ => DirState::Blocked,
        };
        let includes = journal
            .source_files
            .iter()
            .filter_map(|key| location.path_of(key))
            .filter(|path| !path.is_outside())
            .filter_map(|path| {
                let text = vault.read_to_string(&path).ok()?;
                let lines = include_lines(&text);
                (!lines.is_empty()).then_some((path, lines))
            })
            .collect();
        Some(Self {
            dir,
            state,
            includes,
        })
    }

    /// Whether some `include` already reads `path`, a file that may not exist
    /// yet — a glob such as `include prices/*.prices`.
    fn covers(&self, path: &VaultPath) -> bool {
        self.includes.iter().any(|(includer, lines)| {
            matches!(coverage(lines, includer, path, None), Coverage::Covered(_))
        })
    }
}

/// `text`'s live `include` lines (outside `comment` … `end comment`), one per
/// line.
fn include_lines(text: &str) -> String {
    let mut in_comment = false;
    text.lines()
        .filter(|line| {
            let trimmed = line.trim_end();
            if in_comment {
                in_comment = trimmed != "end comment";
                return false;
            }
            if trimmed == "comment" {
                in_comment = true;
                return false;
            }
            line.strip_prefix("include")
                .is_some_and(|rest| rest.starts_with([' ', '\t']))
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// Where each of `symbols` writes its prices: see the module docs for the
/// three rules, and [`Fallback`] for the third.
///
/// A new file's name is [`price_files::file_stem`]'s. When that name is taken
/// — by another symbol in this update (case-insensitively, for the file
/// systems that fold case), or by a file already there that is not simply an
/// empty home for this symbol — `-2`, `-3`, … is appended. Symbols are named
/// in symbol order, so the same journal always gets the same names; once a
/// file holds a symbol's prices, rule 1 keeps it there.
pub(crate) fn route(
    location: &JournalLocation,
    journal: &Journal,
    symbols: &[WirePriceSymbol],
    fallback: Fallback<'_>,
) -> Result<Routing, AppError> {
    let writable: Vec<(journals::JournalTarget, VaultPath)> = location
        .targets(journal)
        .into_iter()
        .filter(|target| target.writable)
        .filter_map(|target| {
            let path = journal_path(location, journal, &target.id)?;
            Some((target, path))
        })
        .collect();
    let keys: Vec<PathBuf> = writable
        .iter()
        .map(|(_, path)| location.key(path))
        .collect();
    let key_refs: Vec<&FsPath> = keys.iter().map(PathBuf::as_path).collect();
    let homes = price_files::homes(&journal.prices, &key_refs);
    let existing = |at: usize| {
        let (target, path) = &writable[at];
        Destination::Existing {
            id: target.id.clone(),
            path: path.clone(),
        }
    };

    // With prices on record, `candidate_targets` lists only the files holding
    // them; with none, its transaction-free-file-else-main-journal guess,
    // which only a click may act on.
    let default_target = match fallback {
        Fallback::Chosen(id) => Some(existing(chosen_target(location, journal, &writable, id)?)),
        Fallback::Auto if journal.prices.is_empty() => None,
        Fallback::Default | Fallback::Auto => candidate_targets(location, journal)
            .into_iter()
            .find_map(|target| {
                writable
                    .iter()
                    .position(|(candidate, _)| candidate.id == target.id)
            })
            .map(existing),
    };

    // One destination per commodity, rates included: `P $ €…` and `P $ £…`
    // both price `$` and go to its one file, named by its code either way.
    let mut sorted: Vec<&WirePriceSymbol> = symbols.iter().collect();
    sorted.sort_by(|a, b| a.symbol.cmp(&b.symbol));
    sorted.dedup_by(|a, b| a.symbol == b.symbol);

    let mut layout: Option<Option<Layout>> = None;
    let mut taken: HashSet<String> = HashSet::new();
    let mut routes = HashMap::new();
    let mut include = false;
    // The commodities each writable file prices, for "is this file already
    // somebody else's" below.
    let priced_in: HashMap<&FsPath, HashSet<&str>> =
        journal
            .prices
            .iter()
            .fold(HashMap::new(), |mut found, price| {
                found
                    .entry(price.source_file())
                    .or_insert_with(HashSet::new)
                    .insert(price.commodity().0.as_str());
                found
            });

    for symbol in sorted {
        if let Some(&at) = homes.get(&symbol.symbol) {
            routes.insert(symbol.symbol.clone(), existing(at));
            continue;
        }
        let layout = layout
            .get_or_insert_with(|| Layout::read(location, journal))
            .as_ref();
        let new_home = layout
            .filter(|layout| layout.state != DirState::Blocked)
            .and_then(|layout| {
                // A rate's file is named by its currency code: `EUR.prices`
                // for `€`, never `_.prices`.
                let stem = price_files::file_stem(
                    symbol
                        .rate
                        .as_ref()
                        .map_or(&symbol.symbol, |pair| &pair.from_iso),
                );
                (1..=MAX_NAME_ATTEMPTS).find_map(|n| {
                    let name = price_files::numbered(&stem, n);
                    if taken.contains(&name.to_ascii_lowercase()) {
                        return None;
                    }
                    let path = layout.dir.child(&name).ok()?;
                    let id = relative_to(&location.root_dir(), &path);
                    match location.vault().stat(&path) {
                        Ok(None) => Some((
                            name,
                            Destination::New {
                                id,
                                path: path.clone(),
                            },
                            layout.covers(&path),
                        )),
                        // Already there: an empty home this journal reads
                        // and Ledgeline may write is this symbol's; anything
                        // else is somebody else's.
                        Ok(Some(_)) => {
                            let at = writable
                                .iter()
                                .position(|(_, candidate)| *candidate == path)?;
                            let others = priced_in
                                .get(key_refs[at])
                                .is_some_and(|commodities| !commodities.is_empty());
                            (!others).then(|| (name, existing(at), true))
                        }
                        Err(_) => None,
                    }
                })
            });
        let (name, destination, covered) = match new_home {
            Some(home) => home,
            None => {
                if let Some(destination) = &default_target {
                    routes.insert(symbol.symbol.clone(), destination.clone());
                }
                continue;
            }
        };
        let creatable_layout = fallback == Fallback::Default
            && journal.prices.is_empty()
            && layout
                .is_some_and(|layout| matches!(layout.state, DirState::Missing | DirState::Empty));
        if covered || creatable_layout {
            include |= !covered;
            taken.insert(name.to_ascii_lowercase());
            routes.insert(symbol.symbol.clone(), destination);
        } else if let Some(destination) = &default_target {
            routes.insert(symbol.symbol.clone(), destination.clone());
        }
    }
    Ok(Routing { routes, include })
}

/// The writable target `id` names, as [`route`]'s index into `writable`.
fn chosen_target(
    location: &JournalLocation,
    journal: &Journal,
    writable: &[(journals::JournalTarget, VaultPath)],
    id: &str,
) -> Result<usize, AppError> {
    if let Some(at) = writable.iter().position(|(target, _)| target.id == id) {
        return Ok(at);
    }
    if location
        .targets(journal)
        .iter()
        .any(|target| target.id == id)
    {
        return Err(AppError::BadRequest(format!(
            "{} cannot be updated: prices can only be written to a regular file inside the \
             journal's own directory, not a symlink or a directory",
            quoted(id)
        )));
    }
    Err(unresolved(id))
}

// ===========================================================================
// Updating: plan (blocking) -> fetch (async) -> apply (blocking)
// ===========================================================================

/// One file an update may write, read once at plan time.
struct PlannedFile {
    id: String,
    path: VaultPath,
    /// `Some` for a file that exists: its text and the [`Revision`] the write,
    /// after the network round trip, must still find. `None` for a new
    /// `prices/` file.
    read: Option<(String, Revision)>,
    /// For a new file, the comment it starts with.
    header: Option<String>,
}

/// Everything phase 2 (the async fetch) and phase 3 (the write) need, computed
/// once against a single snapshot so a concurrent edit mid-fetch is caught by
/// the revision recheck in [`apply_update`] rather than silently mixed in.
pub(crate) struct UpdatePlan {
    /// The vault the files are in — the plan's own, so the write after the
    /// fetch lands in the storage the read came from.
    location: Arc<JournalLocation>,
    files: Vec<PlannedFile>,
    /// Symbol → index into `files`.
    routes: HashMap<String, usize>,
    /// Index into `files` of the main journal, when creating a new file also
    /// means including it from there.
    include_in: Option<usize>,
    as_of: String,
    /// The Holdings base ([`symbols_to_price`]).
    quote: Commodity,
    /// The symbols to fetch: every held symbol that has somewhere to go.
    pub(crate) symbols: Vec<WirePriceSymbol>,
}

impl UpdatePlan {
    /// Whether this plan is for the journal at `main` ([`main_key`]).
    pub(crate) fn is_for(&self, main: &FsPath) -> bool {
        main_key(&self.location) == main
    }
}

/// Which journal `location` is: its main file's key.
pub(crate) fn main_key(location: &JournalLocation) -> PathBuf {
    location.key(location.main())
}

/// Phase 1: work out what to fetch, route every symbol to its file
/// ([`route`]), and read each existing file it names.
///
/// Every currently-held symbol, plus `also`: the button's ticked exchange
/// rates ([`rates_due`]), and the automatic updater's closes, which may price
/// a position sold since (no longer held, but it still needs a file to go
/// to) and its rates.
pub(crate) fn plan_update_with(
    state: &AppState,
    fallback: Fallback<'_>,
    also: Vec<WirePriceSymbol>,
) -> Result<UpdatePlan, AppError> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;
    let location = snapshot.storage().ok_or_else(|| match fallback {
        Fallback::Chosen(id) => unresolved(id),
        Fallback::Default | Fallback::Auto => {
            AppError::BadRequest("no journal is open".to_string())
        }
    })?;
    let as_of = today_utc();
    let (mut symbols, quote) = symbols_to_price(journal, &as_of)?;
    for symbol in also {
        if !symbols.iter().any(|held| held.series() == symbol.series()) {
            symbols.push(symbol);
        }
    }
    let routing = route(&location, journal, &symbols, fallback)?;

    let mut files: Vec<PlannedFile> = Vec::new();
    let mut index_of = |destination: &Destination, symbol: &str| -> Result<usize, AppError> {
        if let Some(at) = files
            .iter()
            .position(|file| file.path == *destination.path())
        {
            return Ok(at);
        }
        let read = match destination {
            Destination::Existing { id, path } => Some(read_journal(&location, path, id)?),
            Destination::New { .. } => None,
        };
        // A rate's file names every currency `symbol` is priced in here.
        let header = || {
            let targets: Vec<&str> = symbols
                .iter()
                .filter(|wanted| wanted.symbol == symbol)
                .filter_map(|wanted| Some(wanted.rate.as_ref()?.to.0.as_str()))
                .collect();
            if targets.is_empty() {
                price_files::header(symbol)
            } else {
                price_files::rate_header(symbol, &targets)
            }
        };
        files.push(PlannedFile {
            id: destination.id().to_string(),
            path: destination.path().clone(),
            read,
            header: destination.is_new().then(header),
        });
        Ok(files.len() - 1)
    };
    let mut routed: Vec<(&String, &Destination)> = routing.routes.iter().collect();
    routed.sort_by(|a, b| a.0.cmp(b.0));
    let routes = routed
        .into_iter()
        .map(|(symbol, destination)| Ok((symbol.clone(), index_of(destination, symbol)?)))
        .collect::<Result<HashMap<String, usize>, AppError>>()?;
    let include_in = if routing.include {
        let main = location.main().clone();
        let id = relative_to(&location.root_dir(), &main);
        Some(index_of(&Destination::Existing { id, path: main }, "")?)
    } else {
        None
    };
    let symbols = symbols
        .into_iter()
        .filter(|symbol| routes.contains_key(&symbol.symbol))
        .collect();

    Ok(UpdatePlan {
        location,
        files,
        routes,
        include_in,
        as_of,
        quote,
        symbols,
    })
}

/// The symbols [`Fallback::Auto`] would write somewhere — what decides whether
/// the automatic updater has anywhere to put a price at all.
pub(crate) fn auto_routes(
    location: &JournalLocation,
    journal: &Journal,
    symbols: &[WirePriceSymbol],
) -> HashSet<String> {
    route(location, journal, symbols, Fallback::Auto)
        .map(|routing| routing.routes.into_keys().collect())
        .unwrap_or_default()
}

/// One symbol's fetch, still unresolved into wire outcomes: every close to
/// record for it, ascending. Empty is "found nothing usable" (`not-found`).
pub(crate) struct FetchOutcome {
    pub(crate) symbol: WirePriceSymbol,
    pub(crate) result: Result<Vec<FetchedPrice>, YahooError>,
    /// What the reply said the instrument is, for the guard in
    /// [`apply_update`].
    pub(crate) instrument: Option<Instrument>,
    /// The currency the closes are quoted in, as Yahoo spells it (`EUR`,
    /// `GBp`); `None` when the reply didn't say.
    pub(crate) currency: Option<String>,
}

impl FetchOutcome {
    /// A fetch's closes, instrument and currency, or its error. The reply's
    /// market quote is not read: it goes to the intraday cache instead.
    pub(crate) fn from_reply(
        symbol: WirePriceSymbol,
        reply: Result<ChartReply<Vec<FetchedPrice>>, YahooError>,
    ) -> Self {
        match reply {
            Ok(reply) => Self {
                symbol,
                result: Ok(reply.data),
                instrument: reply.instrument,
                currency: reply.currency,
            },
            Err(error) => Self {
                symbol,
                result: Err(error),
                instrument: None,
                currency: None,
            },
        }
    }
}

/// Which of the journal's commodities each symbol's fetched prices are
/// written in.
///
/// Yahoo says what currency a reply's closes are in (`meta.currency`). They
/// are written in a journal commodity that stands for that currency
/// ([`CurrencyCodes`]: `€` for EUR, `$` for USD, or for CAD where `$` is
/// tagged `currency: CAD`), in this order: the commodity the symbol is
/// already priced in, the Holdings base, the commodity the books write most.
/// An untagged glyph that names several currencies takes a close in any of
/// them ([`CurrencyCodes::fits`]), so books in `¥` keep their yen prices in
/// `¥`. Books with no commodity for the currency get the ISO code itself
/// (`P SAP.DE 180.00 EUR`) and a warning, except books in bare numbers: they
/// get a bare number, as they always did, and a warning unless a `currency:`
/// tag says their bare numbers are that currency. A quote in hundredths
/// (`GBp`) is divided down to its currency first.
///
/// A reply that names no currency, or one Ledgeline can't read, is written
/// only when its ticker says the currency: a coin looked up as its pair in
/// the base's currency (`BTC-USD` in `$` books) goes in the base. Any other
/// is not written ([`Outcome::Refused`]): the base, the symbol's own `P`
/// lines and its costs can each be in another currency than the one Yahoo
/// quotes it in, so writing in any of them would be a guess that can record
/// the price as the wrong money.
pub(crate) struct PriceCurrencies<'j> {
    journal: &'j Journal,
    base: &'j Commodity,
    as_of: &'j str,
    codes: CurrencyCodes,
    prices: PriceDb,
    /// [`CurrencyCodes::commodities_by_iso`], a pass over every posting, built
    /// only once some price is in neither the symbol's own commodity nor the
    /// base.
    by_iso: OnceCell<BTreeMap<String, Commodity>>,
}

/// What [`PriceCurrencies::written_in`] chose for one symbol.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WrittenIn<'q> {
    pub(crate) commodity: Commodity,
    /// The currency the closes are quoted in, when Yahoo said.
    quote: Option<QuoteCurrency<'q>>,
    /// Why the price is in a currency the books don't otherwise use.
    pub(crate) warning: Option<String>,
}

impl<'j> PriceCurrencies<'j> {
    pub(crate) fn new(journal: &'j Journal, base: &'j Commodity, as_of: &'j str) -> Self {
        Self {
            journal,
            base,
            as_of,
            codes: CurrencyCodes::from_tags(&journal.commodity_tags),
            prices: PriceDb::from_source(&journal.prices),
            by_iso: OnceCell::new(),
        }
    }

    /// Where `symbol`'s closes, quoted in `currency`, are written. `None`
    /// when nothing says what currency they are in.
    pub(crate) fn written_in<'q>(
        &self,
        symbol: &WirePriceSymbol,
        currency: Option<&'q str>,
    ) -> Option<WrittenIn<'q>> {
        let in_base = |quote, warning| WrittenIn {
            commodity: self.base.clone(),
            quote,
            warning,
        };
        let Some(quote) = currency.and_then(quote_currency) else {
            return self.ticker_in_base(symbol).then(|| in_base(None, None));
        };
        let symbol = symbol.symbol.as_str();
        let fits = |commodity: &Commodity| self.codes.fits(&commodity.0, quote.iso);
        let commodity = self
            .prices
            .lookup(&Commodity(symbol.to_string()), self.as_of)
            .map(|priced| priced.commodity.clone())
            .filter(fits)
            .or_else(|| fits(self.base).then(|| self.base.clone()))
            .or_else(|| {
                self.by_iso
                    .get_or_init(|| self.codes.commodities_by_iso(self.journal))
                    .get(quote.iso)
                    .cloned()
            });
        let iso = quote.iso;
        Some(match commodity {
            Some(commodity) => WrittenIn {
                commodity,
                quote: Some(quote),
                warning: None,
            },
            // Books in bare numbers never get a commodity they don't write.
            None if self.base.0.is_empty() => {
                in_base(Some(quote), Some(self.bare_number_warning(symbol, iso)))
            }
            None => WrittenIn {
                commodity: Commodity(iso.to_string()),
                quote: Some(quote),
                warning: Some(format!(
                    "{symbol}'s price is in {iso}, a currency these books have no commodity \
                     for, so it was written as {iso}. If one of your commodities is {iso}, add \
                     currency: {iso} to its commodity directive."
                )),
            },
        })
    }

    /// `symbol`'s ticker names the base's currency itself: a coin's Yahoo
    /// pair in it (`BTC-USD`, or `UNI7083-USD` for a coin-tagged `UNI`), so a
    /// reply that doesn't say its currency is still in the base.
    fn ticker_in_base(&self, symbol: &WirePriceSymbol) -> bool {
        self.codes.iso_code(&self.base.0).is_some_and(|iso| {
            symbol
                .yahoo_ticker
                .strip_suffix(iso)
                .and_then(|coin| coin.strip_suffix('-'))
                .is_some_and(|coin| coin == symbol.symbol || symbol.crypto)
        })
    }

    /// Why a close in `iso` went into these bare-number books as a bare
    /// number: they don't say their bare numbers are `iso`. With no
    /// `currency:` tag on the empty commodity it suggests one; with a tag
    /// naming another currency it says the price may be wrong.
    fn bare_number_warning(&self, symbol: &str, iso: &str) -> String {
        if let Some(declared) = self.codes.iso_code("") {
            return format!(
                "{symbol}'s price is in {iso}, but these books' bare numbers are {declared} \
                 (their currency: tag), and it was written as a bare number all the same. \
                 Check it."
            );
        }
        let declares_bare_numbers = self
            .journal
            .commodity_styles
            .iter()
            .any(|(commodity, _)| commodity.0.is_empty());
        let how = if declares_bare_numbers {
            format!("a currency: tag on their commodity directive, such as currency: {iso}")
        } else {
            format!("a commodity directive, such as commodity 1,000.00 ; currency: {iso}")
        };
        format!(
            "{symbol}'s price is in {iso} and was written as a bare number, like these books' \
             other amounts. Say which currency your bare numbers are with {how}."
        )
    }
}

impl WrittenIn<'_> {
    /// `close`, as quoted, in whole units of [`Self::commodity`]: 7,100
    /// pence is 71 pounds. `None` only past `Dec`'s range.
    fn major(&self, close: Dec) -> Option<Dec> {
        self.quote
            .map_or(Some(close), |quote| quote.to_major(close).ok())
    }
}

/// A file's new `P` lines, keyed `(date, symbol)` for the insertion order.
type NewLines = Vec<((String, String), String)>;

/// Phase 3: fold the fetched quotes into each symbol's file and write them
/// (if anything actually changed). One [`WirePriceResult`] per close, or one
/// per symbol that brought none back. A symbol the plan has no file for is
/// skipped.
///
/// New lines go into each file in date order among its existing `P` lines
/// ([`insert_price_lines`]), so a backfill lands where a person reading the
/// file would look for it rather than after this morning's close.
pub(crate) fn apply_update(
    state: &AppState,
    plan: UpdatePlan,
    fetched: Vec<FetchOutcome>,
) -> Result<WireUpdateResponse, AppError> {
    let snapshot = state.snapshot();
    let journal = &snapshot.journal;

    let mut results: Vec<WirePriceResult> = Vec::with_capacity(fetched.len());
    let mut new_lines: Vec<NewLines> = plan.files.iter().map(|_| Vec::new()).collect();
    let currencies = PriceCurrencies::new(journal, &plan.quote, &plan.as_of);
    // Each price commodity's style, found once: for a code the books never
    // write, finding none means looking through every price.
    let mut styles: HashMap<Commodity, AmountStyle> = HashMap::new();

    for FetchOutcome {
        symbol,
        result,
        instrument,
        currency,
    } in fetched
    {
        let Some(&at) = plan.routes.get(&symbol.symbol) else {
            continue;
        };
        let file = &plan.files[at];
        let prices = match result {
            Err(_error) => {
                results.push(no_price(symbol, Outcome::FetchError));
                continue;
            }
            Ok(prices) if prices.is_empty() => {
                results.push(no_price(symbol, Outcome::NotFound));
                continue;
            }
            Ok(prices) => prices,
        };
        // The guard: a coin-tagged commodity answered by something that is
        // not a coin is never written; a well-known coin symbol priced as
        // something else is written, and said so.
        let name = instrument
            .as_ref()
            .and_then(|instrument| instrument.name.clone());
        let verdict = match &symbol.rate {
            Some(pair) => rate_verdict(pair, &symbol.yahoo_ticker, currency.as_deref()),
            None => judge(&symbol, instrument.as_ref()),
        };
        let warning = match verdict {
            Verdict::Refuse(message) => {
                results.push(WirePriceResult {
                    name,
                    warning: Some(message),
                    ..no_price(symbol, Outcome::Refused)
                });
                continue;
            }
            Verdict::Warn(message) => Some(message),
            Verdict::Accept => symbol.note.clone(),
        };
        // The journal's commodity for the currency Yahoo quoted it in; a
        // rate's is the pair's own, chosen from the books' symbols.
        let written = match &symbol.rate {
            Some(pair) => Some(WrittenIn {
                commodity: pair.to.clone(),
                quote: None,
                warning: None,
            }),
            None => currencies.written_in(&symbol, currency.as_deref()),
        };
        let Some(written) = written else {
            let guess = if plan.quote.0.is_empty() {
                "as a bare number".to_string()
            } else {
                format!("in {}", plan.quote.0)
            };
            let unsaid = format!(
                "Yahoo Finance didn't say which currency {} is priced in, so its price wasn't \
                 recorded: written {guess}, it could be the wrong money.",
                symbol.yahoo_ticker
            );
            results.push(WirePriceResult {
                name,
                warning: Some(match warning {
                    Some(first) => format!("{first} {unsaid}"),
                    None => unsaid,
                }),
                ..no_price(symbol, Outcome::Refused)
            });
            continue;
        };
        let target = symbol.rate.as_ref().map(|pair| pair.to.0.as_str());
        let warning = match (warning, written.warning.clone()) {
            (Some(first), Some(second)) => Some(format!("{first} {second}")),
            (first, second) => first.or(second),
        };
        // The journal's own style for that commodity (two decimals when it
        // established none).
        let style = styles
            .entry(written.commodity.clone())
            .or_insert_with(|| infer_style(journal, &written.commodity, DEFAULT_QUOTE_PLACES))
            .clone();
        for price in prices {
            // The close in whole units (pence to pounds), to its significant
            // digits, never fewer decimals than the style's
            // ([`fetched_quantity`]). Only out of `Dec`'s range is there no
            // such number, which no parsed close reaches.
            //
            // Rounded ABOVE the duplicate branch, not inside the write branch:
            // both outcomes report `price` on the wire, and a `duplicate`
            // echoing the raw `f64` tail while an `updated` echoed `228.00`
            // would be two different answers to one question.
            let Some(close) = written.major(price.quantity) else {
                continue;
            };
            let quantity = fetched_quantity(close, style.precision);
            let on_record = file.read.as_ref().is_some_and(|(text, _)| {
                line_exists(
                    text,
                    &price.date,
                    &symbol.symbol,
                    target,
                    &journal.commodity_aliases,
                )
            });
            let outcome = if on_record {
                Outcome::Duplicate
            } else {
                let amount = Amount {
                    commodity_as_written: None,
                    commodity: written.commodity.clone(),
                    quantity,
                    style: style.clone(),
                    cost: None,
                    lot: None,
                };
                // Quoted when it must be (`"PEPE24478"`): hledger rejects a
                // bare symbol with a digit in it.
                let line = format!(
                    "P {} {} {}",
                    price.date,
                    render_commodity(&symbol.symbol),
                    render_amount(&amount)
                );
                new_lines[at].push(((price.date.clone(), symbol.symbol.clone()), line));
                Outcome::Updated
            };
            results.push(WirePriceResult {
                symbol: symbol.symbol.clone(),
                yahoo_ticker: symbol.yahoo_ticker.clone(),
                outcome,
                journal_id: Some(file.id.clone()),
                date: Some(price.date),
                price: Some(WireDec::from(quantity)),
                commodity: Some(written.commodity.0.clone()),
                name: name.clone(),
                rate: symbol.rate.is_some(),
                warning: warning.clone(),
            });
        }
    }

    let included_as = write_planned(state, &plan, new_lines)?;

    let after = state.snapshot();
    let tally = price_counts(&after.journal);
    let location = after
        .storage()
        .ok_or_else(|| AppError::Internal("the journal is no longer open".to_string()))?;
    let touched: BTreeSet<&str> = results
        .iter()
        .filter_map(|result| result.journal_id.as_deref())
        .chain(
            plan.include_in
                .filter(|_| included_as.is_some())
                .map(|at| plan.files[at].id.as_str()),
        )
        .collect();
    let files = location
        .targets(&after.journal)
        .iter()
        .filter(|target| touched.contains(target.id.as_str()))
        .map(|target| wire_file(&location, &after.journal, target, &tally))
        .collect();
    Ok(WireUpdateResponse {
        files,
        results,
        included_as,
    })
}

/// One file's part of the write: what it holds now (`None` for a new file)
/// and what it is to hold.
struct FileWrite<'a> {
    file: &'a PlannedFile,
    text: String,
}

/// Write `new_lines` (per [`UpdatePlan::files`] index) into the plan's files,
/// creating the new ones, and return the `include` line added to the main
/// journal if one was.
///
/// As safe as a single-file write, across every file:
///
/// 1. **Reparse-and-verify the combined result** before anything is written:
///    every changed file and every new one stand in, at once. A new file is
///    not on disk yet, so a glob `include` cannot find it; the proof reads it
///    through an explicit `include` added to the main journal's stand-in text
///    only, which reads the same `P` lines the glob will.
/// 2. **Check every pinned file** against the revision it was read at; one
///    that changed is a `409` and nothing is written.
/// 3. **Create the new files** (`Vault::create_new`: never over anything, the
///    refusal decided at the create). A failure removes what this write
///    created.
/// 4. **Replace the changed files**, each re-checked right up to its rename
///    ([`write_files_pinned`]), the main journal last, so its `include` never
///    names files that are not there. A failure removes the new files again.
fn write_planned(
    state: &AppState,
    plan: &UpdatePlan,
    new_lines: Vec<NewLines>,
) -> Result<Option<String>, AppError> {
    let mut writes: Vec<FileWrite> = Vec::new();
    let mut created: Vec<FileWrite> = Vec::new();
    for (file, mut lines) in plan.files.iter().zip(new_lines) {
        // By date and symbol, then text: two rates pricing one commodity on
        // one date (`P $ €…`, `P $ £…`) land in the same order whichever
        // fetch came back first.
        lines.sort();
        let inserted = |text: &str| {
            insert_price_lines(
                text,
                lines
                    .iter()
                    .map(|((date, _), line)| (date.as_str(), line.as_str())),
            )
        };
        match &file.read {
            Some((text, _)) => writes.push(FileWrite {
                file,
                text: inserted(text),
            }),
            None if lines.is_empty() => {}
            None => created.push(FileWrite {
                file,
                text: inserted(file.header.as_deref().unwrap_or_default()),
            }),
        }
    }

    // The main journal's `include` only if a file it would read is created.
    let include_at = plan.include_in.filter(|_| !created.is_empty());
    let explicit: Vec<String> = created
        .iter()
        .map(|new| {
            format!(
                "include {}",
                relative_to(&plan.location.root_dir(), &new.file.path)
            )
        })
        .collect();
    let main = plan.location.main();
    let mut verify_main: Option<String> = None;
    for write in &mut writes {
        if write.file.path == *main && !created.is_empty() {
            verify_main = Some(explicit.iter().fold(write.text.clone(), |text, line| {
                with_line_appended(&text, line)
            }));
        }
        if include_at.is_some_and(|at| plan.files[at].path == write.file.path) {
            write.text = with_line_appended(&write.text, PRICES_INCLUDE);
        }
    }
    writes.retain(|write| {
        write
            .file
            .read
            .as_ref()
            .is_some_and(|(text, _)| *text != write.text)
    });
    if writes.is_empty() && created.is_empty() {
        return Ok(None);
    }

    // 1. The proof.
    let vault = plan.location.vault();
    let mut overrides: HashMap<VaultPath, String> = writes
        .iter()
        .chain(&created)
        .map(|write| (write.file.path.clone(), write.text.clone()))
        .collect();
    if !created.is_empty() {
        let main_text = match verify_main {
            Some(text) => text,
            None => {
                let text = vault.read_to_string(main).map_err(|error| {
                    AppError::Internal(format!("your journal could not be read: {}", error.kind()))
                })?;
                explicit
                    .iter()
                    .fold(text, |text, line| with_line_appended(&text, line))
            }
        };
        overrides.insert(main.clone(), main_text);
    }
    plan.location.reparse(&overrides).map_err(|_| {
        AppError::BadRequest(format!(
            "the fetched prices could not be added to {}: doing so would make your journal \
             unreadable, so nothing was written",
            writes
                .iter()
                .chain(&created)
                .map(|write| quoted(&write.file.id))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;

    // 2. Every pin, before anything is written.
    for write in &writes {
        let Some((_, revision)) = &write.file.read else {
            continue;
        };
        let current = match vault.read_pinned(&write.file.path, None) {
            Ok((_, current)) => Some(current),
            Err(error) if error.is_not_regular_file() || error.is_not_found() => None,
            Err(error) => {
                return Err(AppError::Internal(format!(
                    "{} could not be read: {}. Nothing was changed.",
                    quoted(&write.file.id),
                    error.kind()
                )));
            }
        };
        if !current.is_some_and(|current| revision.matches(&current)) {
            return Err(stale(&write.file.id));
        }
    }

    // 3. The new files.
    let dir_existed = created
        .first()
        .and_then(|new| new.file.path.parent())
        .is_none_or(|dir| vault.is_dir(&dir));
    let mut made: Vec<&VaultPath> = Vec::new();
    let undo = |made: &[&VaultPath]| {
        for path in made {
            if let Err(error) = vault.remove_file(path) {
                eprintln!(
                    "ledgeline: a new prices file could not be removed after a failed update: {}",
                    error.kind()
                );
            }
        }
        if !dir_existed && let Some(dir) = made.first().and_then(|path| path.parent()) {
            // Best effort, and only ever an empty folder this write made.
            let _ = vault.remove_dir(&dir);
        }
    };
    for new in &created {
        let result = new
            .file
            .path
            .parent()
            .map_or(Ok(()), |dir| vault.create_dir_all(&dir))
            .and_then(|()| vault.create_new(&new.file.path, new.text.as_bytes()));
        if let Err(error) = result {
            undo(&made);
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return Err(AppError::Conflict(format!(
                    "a file called {} appeared beside your journal while prices were being \
                     fetched, and Ledgeline will not write over it, so nothing was written. Try \
                     again.",
                    quoted(&new.file.id)
                )));
            }
            return Err(AppError::Internal(format!(
                "{} could not be created: {}. Nothing was changed.",
                quoted(&new.file.id),
                error.kind()
            )));
        }
        made.push(&new.file.path);
    }

    // 4. The changed files, the main journal last.
    writes.sort_by_key(|write| write.file.path == *main);
    let pinned: Vec<(VaultPath, String, Revision)> = writes
        .iter()
        .filter_map(|write| {
            let (_, revision) = write.file.read.as_ref()?;
            Some((
                write.file.path.clone(),
                write.text.clone(),
                revision.clone(),
            ))
        })
        .collect();
    if let Err(error) = write_files_pinned(&**vault, &pinned) {
        undo(&made);
        return Err(match error {
            EditError::ExternalChange => AppError::Conflict(
                "a prices file changed on disk while prices were being fetched, so nothing was \
                 written. Try again."
                    .to_string(),
            ),
            EditError::Io(error) => AppError::Internal(format!(
                "the fetched prices could not be written: {}",
                error.kind()
            )),
            _ => AppError::Internal("the fetched prices could not be written".to_string()),
        });
    }

    if let Some(Err(error)) = state.reopen_editor() {
        eprintln!("ledgeline: the journal could not be re-read after a price update: {error}");
    }
    Ok(include_at.map(|_| PRICES_INCLUDE.to_string()))
}

/// `text` with `line` added as its last line, in the file's own line ending,
/// a missing final newline supplied first.
fn with_line_appended(text: &str, line: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lead = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        newline
    };
    format!("{text}{lead}{line}{newline}")
}

/// The guard for an exchange rate: Yahoo's reply must be in the currency
/// the rate is written in, or the number would be recorded as the wrong
/// money. A reply that names no currency is taken as asked.
fn rate_verdict(pair: &RatePair, ticker: &str, currency: Option<&str>) -> Verdict {
    let Some(currency) = currency else {
        return Verdict::Accept;
    };
    match quote_currency(currency) {
        Some(quote) if quote.iso == pair.to_iso && quote.minor_places == 0 => Verdict::Accept,
        _ => Verdict::Refuse(format!(
            "Yahoo Finance answered {ticker} in {currency}, not {}, so the rate was not \
             recorded.",
            pair.to_iso
        )),
    }
}

/// A symbol's result when it brought back no close at all.
fn no_price(symbol: WirePriceSymbol, outcome: Outcome) -> WirePriceResult {
    WirePriceResult {
        rate: symbol.rate.is_some(),
        warning: symbol.note,
        symbol: symbol.symbol,
        yahoo_ticker: symbol.yahoo_ticker,
        outcome,
        journal_id: None,
        date: None,
        price: None,
        commodity: None,
        name: None,
    }
}

/// The decimals a fetched price gets in a journal that never wrote its base
/// commodity with any: a currency's usual two.
const DEFAULT_QUOTE_PLACES: u32 = 2;

/// A fetched price as written: [`SIGNIFICANT_DIGITS`] significant digits
/// (half-even), at most [`MAX_FETCHED_QUOTE_PLACES`] decimals, trailing zeros
/// dropped — but never fewer decimals than `floor`, the base currency's own
/// precision, so `$61,656.01` stays two-decimal and `$228` reads `$228.00`.
///
/// Only the `P` line's number changes: how the base currency DISPLAYS comes
/// from posting amounts (`journal_meta::report_styles`), never from prices, so
/// a `$0.00000358` price does not make every dollar amount eight-decimal.
fn fetched_quantity(raw: Dec, floor: u32) -> Dec {
    let bounded = round_to_places(raw, MAX_FETCHED_QUOTE_PLACES);
    let places = significant_places(bounded)
        .min(MAX_FETCHED_QUOTE_PLACES)
        .max(floor);
    let trimmed = round_to_places(bounded, places).normalized();
    if trimmed.places < floor {
        trimmed.rounded(floor).unwrap_or(trimmed)
    } else {
        trimmed
    }
}

/// The fractional digits `value` needs to show [`SIGNIFICANT_DIGITS`]
/// significant digits: none past them for `61656.01`, six past the leading
/// zeros for `0.00000358`. Zero needs none.
fn significant_places(value: Dec) -> u32 {
    let digits = value
        .mantissa
        .unsigned_abs()
        .checked_ilog10()
        .map_or(0, |log| log + 1);
    if digits == 0 {
        return 0;
    }
    // `digits - places` is how many digits sit left of the point (zero or
    // less for a value under one).
    let integer_digits = i64::from(digits) - i64::from(value.places);
    let wanted = i64::from(SIGNIFICANT_DIGITS) - integer_digits;
    u32::try_from(wanted.max(0)).unwrap_or(u32::MAX)
}

/// Round `value` to exactly `places` fractional digits, half-even. A no-op
/// when `value` already has `places` or fewer (this only ever REMOVES
/// precision `Dec` does not need — see [`MAX_FETCHED_QUOTE_PLACES`] and
/// [`apply_update`] for why a fetched quote is rounded, twice, through this).
fn round_to_places(value: Dec, places: u32) -> Dec {
    if value.places <= places {
        return value;
    }
    // Checked, not `pow`: from 39 dropped places up there is no `i128` divisor,
    // and an unchecked one panics. Such a value is under 10^38 / 10^39 in
    // magnitude, which is below half a unit of the target scale — zero.
    // (`Dec::rounded` is not a substitute: it rounds half away from zero.)
    let Some(divisor) = 10i128.checked_pow(value.places - places) else {
        return Dec::new(0, places);
    };
    let quotient = value.mantissa / divisor;
    let remainder = (value.mantissa % divisor).abs();
    let half = divisor / 2;
    let round_up = remainder > half || (remainder == half && quotient % 2 != 0);
    let mantissa = if round_up {
        quotient + value.mantissa.signum()
    } else {
        quotient
    };
    Dec::new(mantissa, places)
}

/// `text` with each `(date, line)` of `lines` inserted where it belongs in
/// date order among the file's `P` directives: straight after the LAST `P`
/// line dated on or before it, scanning from the end. `lines` must already be
/// in `(date, symbol)` order; each lands after the ones before it, so lines
/// added on one date stay together, after that date's existing lines, in
/// symbol order.
///
/// Why not just append: a price file is a dated history that people read and
/// diff, and a weekly backfill appended after today's close would put six
/// weeks of September below November. Inserting keeps the file in the order
/// it was (presumably) in.
///
/// What it never does is move anything already there. No existing line —
/// user `P` lines, comments, blank lines, other directives — is reordered or
/// rewritten; new lines only go BETWEEN lines, byte-exact everywhere else. So a
/// file that is already out of order stays exactly as out of order as it was;
/// scanning from the end means a new line lands after the last line that
/// could precede it, which in a file that is mostly appended to is where the
/// most recent history is. A new line older than every `P` line goes before
/// the first one; a file with no `P` lines at all is appended to, the one
/// position provably unable to change anything already in it (the argument
/// `budget_api::create_budget_file`'s `include` placement makes).
///
/// A `P` line inside a `comment` … `end comment` block is not a price and
/// is never inserted next to: a line placed there would parse fine and be
/// silently ignored.
fn insert_price_lines<'a>(text: &str, lines: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // Each existing line WITH its own terminator, so joining them back is
    // byte-exact; `Some(date)` on the ones that are live `P` directives.
    let mut in_comment = false;
    let mut segments: Vec<(String, Option<String>)> = text
        .split_inclusive('\n')
        .map(|segment| {
            let content = segment.trim_end_matches(['\r', '\n']);
            let date = (!comment_block(content, &mut in_comment))
                .then(|| price_line_date(content))
                .flatten();
            (segment.to_string(), date)
        })
        .collect();

    for (date, line) in lines {
        let after_last_earlier = segments
            .iter()
            .rposition(|(_, existing)| existing.as_deref().is_some_and(|d| d <= date))
            .map(|index| index + 1);
        let before_first = || segments.iter().position(|(_, existing)| existing.is_some());
        let at = after_last_earlier
            .or_else(before_first)
            .unwrap_or(segments.len());
        // The line it follows may be the file's last, with no terminator.
        if let Some((previous, _)) = at.checked_sub(1).and_then(|i| segments.get_mut(i))
            && !previous.ends_with('\n')
        {
            previous.push_str(newline);
        }
        segments.insert(at, (format!("{line}{newline}"), Some(date.to_string())));
    }
    segments.into_iter().map(|(segment, _)| segment).collect()
}

/// Whether `line` is part of a `comment` … `end comment` block, its first and
/// last lines included. `inside` carries the answer from line to line.
fn comment_block(line: &str, inside: &mut bool) -> bool {
    let was_inside = *inside;
    let end = if was_inside { "end comment" } else { "comment" };
    if line.trim_end() == end {
        *inside = !was_inside;
    }
    was_inside || *inside
}

/// The date of a live `P` directive line, as written.
fn price_date_token(line: &str) -> Option<&str> {
    line.strip_prefix('P')
        .filter(|rest| rest.starts_with([' ', '\t']))?
        .split_whitespace()
        .next()
}

/// Whether `line` is a live `P` directive dated `date` (ISO). A date already
/// in that form, as nearly every line of a prices file has, is only compared.
fn is_price_line_on(line: &str, date: &str) -> bool {
    price_date_token(line).is_some_and(|token| {
        token == date
            || (token.split('-').map(str::len).ne([4, 2, 2])
                && price_line_date(line).as_deref() == Some(date))
    })
}

/// The date of a live `P` directive line, as ISO `YYYY-MM-DD`, or `None` for
/// any other line. A directive starts at column 0 — an indented `P` is a
/// posting's content, not a price — and hledger accepts `/` and `.` as date
/// separators and unpadded months and days, so those are normalised for the
/// comparison (the line itself is never rewritten).
fn price_line_date(line: &str) -> Option<String> {
    let mut parts = price_date_token(line)?.split(['-', '/', '.']);
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let number = |part: &str, width: usize| {
        (!part.is_empty() && part.len() <= width && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("{part:0>width$}"))
    };
    Some(format!(
        "{}-{}-{}",
        number(year, 4).filter(|year| year.len() == 4 && !year.starts_with('0'))?,
        number(month, 2)?,
        number(day, 2)?
    ))
}

/// Does `text` already have a live `P DATE [TIME] SYMBOL ...` line for this
/// date and symbol, in any form the parser reads ([`split_price_line`])?
///
/// With a `target`, only a line priced in that commodity counts: an exchange
/// rate's commodity can be priced in two currencies on one date (`P $ ₹83`
/// and `P $ €0.92`), and one is not the other.
///
/// Each side is read as hledger reads it: a symbol in `aliases` is its
/// canonical commodity, so under `commodity USD ; alias: $` a line
/// `P DATE € $1.08` is a rate in `USD`. Two spellings the books do not alias
/// (`$` and `USD`) are two commodities, each valued by its own `P` lines.
fn line_exists(
    text: &str,
    date: &str,
    symbol: &str,
    target: Option<&str>,
    aliases: &[CommodityAlias],
) -> bool {
    let mut in_comment = false;
    text.lines().any(|line| {
        !comment_block(line, &mut in_comment)
            && is_price_line_on(line, date)
            && split_price_line(line).is_some_and(|(_, commodity, price)| {
                canonical(&commodity, aliases) == symbol
                    && target
                        .is_none_or(|target| priced_in(price.split_whitespace(), target, aliases))
            })
    })
}

/// The commodity `written` names: the canonical one when it is an `alias:`
/// symbol, else itself.
fn canonical<'a>(written: &'a str, aliases: &'a [CommodityAlias]) -> &'a str {
    aliases
        .iter()
        .find(|alias| alias.symbol == written)
        .map_or(written, |alias| alias.commodity.0.as_str())
}

/// Whether the rest of a `P` line, after its commodity, is an amount in
/// `target`: what is left once the number (digits, marks, signs, spaces) and
/// any comment are taken away.
fn priced_in<'a>(
    tokens: impl Iterator<Item = &'a str>,
    target: &str,
    aliases: &[CommodityAlias],
) -> bool {
    let amount: String = tokens.take_while(|token| !token.starts_with(';')).collect();
    let symbol: String = amount
        .split(';')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_ascii_digit() && !matches!(c, '.' | ',' | '-' | '+' | '\'' | '_'))
        .collect();
    canonical(symbol.trim_matches('"'), aliases) == target
}

// ===========================================================================
// Handles, parsing and errors
// ===========================================================================

/// The path a `journalId` names, taken from the files the parse actually read.
/// Mirrors `budget_api::journal_path` exactly.
fn journal_path(location: &JournalLocation, journal: &Journal, id: &str) -> Option<VaultPath> {
    location.source_path(journal, id)
}

/// Layer 1: shape, before any filesystem call. Mirrors
/// `budget_api::validate_journal_id` exactly — duplicated rather than shared,
/// the existing convention across this route-family of modules.
fn validate_journal_id(id: &str) -> Result<(), AppError> {
    let refuse = |why: &str| {
        Err(AppError::BadRequest(format!(
            "{} is not a journal id: {why}",
            quoted(id)
        )))
    };
    if id.is_empty() {
        return refuse("it is empty");
    }
    if id.len() > MAX_ID_BYTES {
        return refuse("it is longer than any path this system can hold");
    }
    if id.starts_with('/') || id.contains('\\') || id.contains(':') {
        return refuse("it must be a relative path with forward slashes");
    }
    if id.chars().any(char::is_control) {
        return refuse("it contains a control character");
    }
    let components: Vec<&str> = id.split('/').collect();
    if components.len() > MAX_ID_COMPONENTS {
        return refuse("it has more path components than the journal scan produces");
    }
    if components
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return refuse("every component must be a plain file or directory name");
    }
    Ok(())
}

/// Read one journal file, reporting only what the caller already knows, with
/// the [`Revision`] a later write of it must still match — identity and
/// fingerprint from one read.
///
/// Never follows a symlink: the path is the real one the snapshot resolved, so
/// a link there now was swapped in since, and that is a stale revision.
fn read_journal(
    location: &JournalLocation,
    path: &VaultPath,
    id: &str,
) -> Result<(String, Revision), AppError> {
    read_pinned_text(location, path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            return stale(id);
        }
        AppError::Internal(format!(
            "{} could not be read: {}",
            quoted(id),
            error.kind()
        ))
    })
}

/// A journal file's text and the [`Revision`] a later write of it must still
/// match — identity and fingerprint from one read, never through a link at the
/// final component. As an `io::Error` so callers branch on its kind: a symlink
/// or non-regular file is `InvalidInput`, non-UTF-8 is `InvalidData`.
fn read_pinned_text(
    location: &JournalLocation,
    path: &VaultPath,
) -> std::io::Result<(String, Revision)> {
    let (bytes, revision) = location
        .vault()
        .read_pinned(path, None)
        .map_err(std::io::Error::from)?;
    let text = String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    Ok((text, revision))
}

/// A `404` that quotes only the caller's own handle.
fn unresolved(id: &str) -> AppError {
    AppError::NotFound(format!("no journal file called {}", quoted(id)))
}

/// A `409`: the file changed on disk between the plan and the write.
fn stale(id: &str) -> AppError {
    AppError::Conflict(format!(
        "{} changed on disk while prices were being fetched, so nothing was written. Try again.",
        quoted(id)
    ))
}

/// A caller-supplied handle, escaped and clipped for an error body.
fn quoted(value: &str) -> String {
    const MAX_CHARS: usize = 120;
    let clipped: String = value.chars().take(MAX_CHARS).collect();
    let ellipsis = if clipped.chars().count() < value.chars().count() {
        "…"
    } else {
        ""
    };
    format!("{clipped:?}{ellipsis}")
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use ledgeline_core::model::{Commodity as CoreCommodity, PriceDirective};
    use std::path::PathBuf;

    fn parsed(text: &str) -> Journal {
        ledgeline_core::parse_journal(text, "test.journal").expect("parses")
    }

    fn fixture(name: &str) -> Journal {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/conversions")
            .join(name);
        parsed(&std::fs::read_to_string(path).expect("the fixture reads"))
    }

    /// `(commodity, warned)` for `symbol`'s closes quoted in `currency`,
    /// `None` when they are not written.
    fn written_as(
        journal: &Journal,
        base: &str,
        symbol: &WirePriceSymbol,
        currency: Option<&str>,
    ) -> Option<(String, bool)> {
        let base = Commodity(base.to_string());
        let written =
            PriceCurrencies::new(journal, &base, "2026-07-01").written_in(symbol, currency)?;
        Some((written.commodity.0, written.warning.is_some()))
    }

    /// [`written_as`] for a stock looked up as itself, which is written.
    fn written_in(
        journal: &Journal,
        base: &str,
        symbol: &str,
        currency: Option<&str>,
    ) -> (String, bool) {
        written_as(journal, base, &WirePriceSymbol::plain(symbol), currency)
            .unwrap_or_else(|| panic!("{symbol} is written"))
    }

    /// The ₹ book's dollars and euros are its own `$` and `€`: an AAPL close
    /// is never written in rupees, nor SAP's euros as dollars.
    #[test]
    fn each_price_goes_in_the_books_commodity_for_its_currency() {
        let journal = fixture("multi-currency.journal");
        for base in ["₹", "$"] {
            assert_eq!(
                written_in(&journal, base, "AAPL", Some("USD")),
                ("$".to_string(), false)
            );
            assert_eq!(
                written_in(&journal, base, "SAP", Some("EUR")),
                ("€".to_string(), false)
            );
            assert_eq!(
                written_in(&journal, base, "VTI", Some("USD")),
                ("$".to_string(), false)
            );
        }
        assert_eq!(
            written_in(&journal, "₹", "INFY", Some("INR")),
            ("₹".to_string(), false)
        );
    }

    /// A reply that doesn't say its currency, or says something unreadable,
    /// is not written: in these rupee books AAPL is a dollar stock, and in
    /// the base it would read `P … AAPL ₹210`. A coin's pair in the base's
    /// currency says it in the ticker, so it still goes in the base.
    #[test]
    fn a_price_with_no_currency_is_written_only_when_its_ticker_names_it() {
        let journal = fixture("multi-currency.journal");
        assert_eq!(
            written_as(&journal, "₹", &WirePriceSymbol::plain("AAPL"), None),
            None
        );
        assert_eq!(
            written_as(
                &journal,
                "₹",
                &WirePriceSymbol::plain("AAPL"),
                Some("dollars")
            ),
            None
        );

        let coin = |ticker: &str, crypto: bool| WirePriceSymbol {
            yahoo_ticker: ticker.to_string(),
            crypto,
            ..WirePriceSymbol::plain("UNI")
        };
        let in_base = Some(("₹".to_string(), false));
        assert_eq!(
            written_as(&journal, "₹", &coin("UNI-INR", false), None),
            in_base
        );
        assert_eq!(
            written_as(&journal, "₹", &coin("UNI7083-INR", true), None),
            in_base
        );
        assert_eq!(
            written_as(&journal, "₹", &coin("UNI7083-INR", false), None),
            None
        );
        assert_eq!(
            written_as(&journal, "₹", &coin("UNI-USD", true), None),
            None
        );
        assert_eq!(
            written_as(&journal, "$", &coin("UNI-USD", true), None),
            Some(("$".to_string(), false))
        );
    }

    /// A currency the books never write is written as its ISO code, and
    /// said so.
    #[test]
    fn a_currency_the_books_dont_use_is_written_as_its_code_with_a_warning() {
        let journal = parsed(
            "commodity $1,000.00\n\n2026-01-05 buy\n    assets:broker    2 SAP.DE @ $190.00\n    \
             assets:cash\n",
        );
        let base = Commodity("$".to_string());
        let written = PriceCurrencies::new(&journal, &base, "2026-07-01")
            .written_in(&WirePriceSymbol::plain("SAP.DE"), Some("EUR"))
            .expect("written");
        assert_eq!(written.commodity.0, "EUR");
        let warning = written.warning.expect("a warning");
        assert!(warning.contains("SAP.DE's price is in EUR"), "{warning}");
        assert!(warning.contains("currency: EUR"), "{warning}");
    }

    /// Where `$` is tagged `currency: CAD`, a Canadian close is `$` and a US
    /// one is not.
    #[test]
    fn a_currency_tag_decides_which_dollar_a_price_is_in() {
        let journal = fixture("dollar-is-cad.journal");
        assert_eq!(
            written_in(&journal, "$", "SHOP", Some("CAD")),
            ("$".to_string(), false)
        );
        assert_eq!(
            written_in(&journal, "$", "AAPL", Some("USD")),
            ("USD".to_string(), true)
        );
    }

    /// A symbol already priced in one spelling of a currency keeps it.
    #[test]
    fn a_symbol_keeps_the_spelling_it_is_already_priced_in() {
        let journal = parsed(
            "P 2026-01-02 SAP 170.00 EUR\n\n2026-01-05 eat\n    expenses:food    €10.00\n    \
             assets:cash\n\n2026-01-06 eat\n    expenses:food    €10.00\n    assets:cash\n",
        );
        assert_eq!(
            written_in(&journal, "$", "SAP", Some("EUR")),
            ("EUR".to_string(), false)
        );
        assert_eq!(
            written_in(&journal, "$", "ADS", Some("EUR")),
            ("€".to_string(), false),
            "a symbol with no price of its own takes the most written"
        );
    }

    /// Books in `¥`, `kr` or `₨` keep writing it for the currencies it may
    /// mean, with no warning; another currency still gets its code.
    #[test]
    fn a_glyph_naming_several_currencies_keeps_their_prices() {
        for (glyph, isos) in [
            ("¥", &["JPY", "CNY"][..]),
            ("kr", &["SEK", "NOK", "DKK", "ISK"][..]),
            ("₨", &["PKR", "LKR", "NPR", "INR"][..]),
        ] {
            let journal = parsed(&format!(
                "2026-01-05 lunch\n    expenses:food    {glyph}1200\n    assets:cash\n"
            ));
            for iso in isos {
                assert_eq!(
                    written_in(&journal, glyph, "LOCAL", Some(iso)),
                    (glyph.to_string(), false),
                    "{glyph} {iso}"
                );
            }
            assert_eq!(
                written_in(&journal, glyph, "AAPL", Some("USD")),
                ("USD".to_string(), true),
                "{glyph}"
            );
            assert_eq!(
                written_in(&journal, "$", "LOCAL", Some(isos[0])),
                (glyph.to_string(), false),
                "the most written, when the base isn't it"
            );
        }
        // Tagged, the glyph is one currency only.
        let yuan = parsed(
            "commodity ¥1,000.00  ; currency: CNY\n\n2026-01-05 lunch\n    expenses:food    \
             ¥80\n    assets:cash\n",
        );
        assert_eq!(
            written_in(&yuan, "¥", "7203.T", Some("JPY")),
            ("JPY".to_string(), true)
        );
    }

    /// Books in bare numbers get bare prices, never a commodity they don't
    /// write, and a note unless a tag says the bare numbers are the price's
    /// currency.
    #[test]
    fn a_bare_number_book_keeps_bare_prices() {
        const ENTRY: &str = "2026-01-05 lunch\n    expenses:food    12.00\n    assets:cash\n";
        let warning = |journal: &Journal, currency: &str| {
            let base = Commodity(String::new());
            let written = PriceCurrencies::new(journal, &base, "2026-07-01")
                .written_in(&WirePriceSymbol::plain("AAPL"), Some(currency))
                .expect("written");
            assert_eq!(written.commodity.0, "", "a bare number");
            written.warning
        };

        let untagged = parsed(ENTRY);
        let hint = warning(&untagged, "USD").expect("a note");
        assert!(hint.contains("AAPL's price is in USD"), "{hint}");
        assert!(
            hint.contains("commodity 1,000.00 ; currency: USD"),
            "{hint}"
        );

        let styled = parsed(&format!("commodity 1.000,00\n\n{ENTRY}"));
        let hint = warning(&styled, "USD").expect("a note");
        assert!(
            hint.contains("a currency: tag on their commodity directive"),
            "{hint}"
        );
        assert!(!hint.contains("1,000.00"), "{hint}");

        let usd = parsed(&format!("commodity 1,000.00  ; currency: USD\n\n{ENTRY}"));
        assert_eq!(warning(&usd, "USD"), None, "the tag says so");
        let other = warning(&usd, "EUR").expect("a note");
        assert!(other.contains("bare numbers are USD"), "{other}");

        // A commodity the books do write still takes its own currency.
        let euros = parsed(&format!(
            "{ENTRY}\n2026-01-06 coffee\n    expenses:food    €3.00\n    assets:cash\n"
        ));
        assert_eq!(
            written_in(&euros, "", "SAP", Some("EUR")),
            ("€".to_string(), false)
        );
        // A reply with no currency isn't written as a bare number either,
        // unless the bare numbers' tag names its ticker's currency.
        assert_eq!(
            written_as(&untagged, "", &WirePriceSymbol::plain("AAPL"), None),
            None
        );
        let coin = WirePriceSymbol {
            yahoo_ticker: "BTC-USD".to_string(),
            ..WirePriceSymbol::plain("BTC")
        };
        assert_eq!(written_as(&untagged, "", &coin, None), None);
        assert_eq!(
            written_as(&usd, "", &coin, None),
            Some((String::new(), false))
        );
    }

    /// London's pence are divided down to pounds.
    #[test]
    fn a_close_in_pence_is_written_in_pounds() {
        let journal = parsed("2026-01-05 tea\n    expenses:food    £3.00\n    assets:cash\n");
        let base = Commodity("$".to_string());
        let currencies = PriceCurrencies::new(&journal, &base, "2026-07-01");
        let written = currencies
            .written_in(&WirePriceSymbol::plain("VOD.L"), Some("GBp"))
            .expect("written");
        assert_eq!(written.commodity.0, "£");
        assert_eq!(
            written.major(Dec::new(710_050, 2)),
            Some(Dec::new(710_050, 4))
        );
        let rand = currencies
            .written_in(&WirePriceSymbol::plain("NPN.JO"), Some("ZAc"))
            .expect("written");
        assert_eq!(rand.commodity.0, "ZAR");
        assert_eq!(rand.major(Dec::new(100, 0)), Some(Dec::new(1, 0)));
    }

    fn price_directive(date: &str, commodity: &str, source_file: &str) -> PriceDirective {
        use ledgeline_core::decimal::Dec;
        use ledgeline_core::model::{Amount, AmountStyle, CommoditySide};
        PriceDirective {
            date: date.to_string(),
            commodity: CoreCommodity(commodity.to_string()),
            price: Amount {
                commodity_as_written: None,
                commodity: CoreCommodity("$".to_string()),
                quantity: Dec::new(100, 2),
                style: AmountStyle {
                    side: CommoditySide::Left,
                    spaced: false,
                    decimal_mark: Some('.'),
                    digit_groups: None,
                    precision: 2,
                },
                cost: None,
                lot: None,
            },
            source_file: PathBuf::from(source_file),
        }
    }

    // --- routing ----------------------------------------------------------

    /// `main.journal` plus `files`, parsed through an in-memory vault.
    fn books(main: &str, files: &[(&str, &str)]) -> (JournalLocation, Journal) {
        let vault = files.iter().fold(
            ledgeline_core::vault::MemVault::new().with_file("main.journal", main),
            |vault, (name, text)| vault.with_file(name, text),
        );
        let main_path = VaultPath::new("main.journal").expect("a vault path");
        let journal = ledgeline_core::parse::parse_journal_in(&vault, &main_path, &HashMap::new())
            .expect("the books parse")
            .journal;
        (JournalLocation::new(Arc::new(vault), main_path), journal)
    }

    /// Each symbol's file id, `+` marking one to be created.
    fn routed(
        location: &JournalLocation,
        journal: &Journal,
        symbols: &[&str],
        fallback: Fallback<'_>,
    ) -> (Vec<(String, String)>, bool) {
        let wanted: Vec<WirePriceSymbol> =
            symbols.iter().map(|s| WirePriceSymbol::plain(s)).collect();
        let routing = route(location, journal, &wanted, fallback).expect("routes");
        let mut routes: Vec<(String, String)> = routing
            .routes
            .iter()
            .map(|(symbol, destination)| {
                let mark = if destination.is_new() { "+" } else { "" };
                (symbol.clone(), format!("{mark}{}", destination.id()))
            })
            .collect();
        routes.sort();
        (routes, routing.include)
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect()
    }

    const TWO_FILES: &str = "include a.journal\ninclude b.journal\n";

    #[test]
    fn route_sends_each_symbol_to_the_file_with_its_newest_price() {
        let (location, journal) = books(
            TWO_FILES,
            &[
                (
                    "a.journal",
                    "P 2026-01-01 AAPL $1\nP 2026-02-01 AAPL $1\nP 2026-06-01 MSFT $1\n",
                ),
                ("b.journal", "P 2026-03-01 AAPL $1\nP 2026-01-01 MSFT $1\n"),
            ],
        );
        for fallback in [
            Fallback::Default,
            Fallback::Auto,
            Fallback::Chosen("main.journal"),
        ] {
            assert_eq!(
                routed(&location, &journal, &["AAPL", "MSFT"], fallback),
                (
                    pairs(&[("AAPL", "b.journal"), ("MSFT", "a.journal")]),
                    false
                ),
                "{fallback:?}"
            );
        }
    }

    #[test]
    fn route_breaks_a_tie_by_line_count_then_file_order() {
        let (location, journal) = books(
            TWO_FILES,
            &[
                ("a.journal", "P 2026-06-01 AAPL $1\nP 2026-06-01 VTI $1\n"),
                (
                    "b.journal",
                    "P 2026-05-01 AAPL $1\nP 2026-06-01 AAPL $1\nP 2026-06-01 VTI $1\n",
                ),
            ],
        );
        // Both files hold no transactions, so the target order is the parse
        // order: a.journal first.
        assert_eq!(
            routed(&location, &journal, &["AAPL", "VTI"], Fallback::Default).0,
            pairs(&[("AAPL", "b.journal"), ("VTI", "a.journal")])
        );
    }

    #[test]
    fn route_falls_back_to_the_named_or_most_priced_file_without_a_prices_directory() {
        let (location, journal) = books(
            "include a.journal\ninclude b.journal\ninclude c.journal\n",
            &[
                ("a.journal", "P 2026-06-01 AAPL $1\n"),
                ("b.journal", "P 2026-06-01 VTI $1\nP 2026-06-01 BND $1\n"),
                ("c.journal", "; nothing yet\n"),
            ],
        );
        let symbols = ["AAPL", "NEW"];
        assert_eq!(
            routed(&location, &journal, &symbols, Fallback::Default),
            (pairs(&[("AAPL", "a.journal"), ("NEW", "b.journal")]), false)
        );
        assert_eq!(
            routed(&location, &journal, &symbols, Fallback::Auto).0,
            pairs(&[("AAPL", "a.journal"), ("NEW", "b.journal")])
        );
        assert_eq!(
            routed(&location, &journal, &symbols, Fallback::Chosen("c.journal")).0,
            pairs(&[("AAPL", "a.journal"), ("NEW", "c.journal")])
        );
    }

    #[test]
    fn route_creates_a_file_in_an_included_prices_directory() {
        let (location, journal) = books(
            "include prices/*.prices\n",
            &[("prices/AAPL.prices", "P 2026-06-01 AAPL $1\n")],
        );
        for fallback in [
            Fallback::Default,
            Fallback::Auto,
            Fallback::Chosen("main.journal"),
        ] {
            assert_eq!(
                routed(&location, &journal, &["AAPL", "MSFT"], fallback),
                (
                    pairs(&[
                        ("AAPL", "prices/AAPL.prices"),
                        ("MSFT", "+prices/MSFT.prices")
                    ]),
                    false
                ),
                "{fallback:?}: the layout the user chose wins over any fallback"
            );
        }
    }

    /// A commented-out include, or one in a `comment` block, reads nothing.
    #[test]
    fn route_ignores_an_include_that_is_commented_out() {
        let (location, journal) = books(
            "; include prices/*.prices\ncomment\ninclude prices/*.prices\nend comment\n\
             include a.journal\n",
            &[("a.journal", "P 2026-06-01 AAPL $1\n")],
        );
        assert_eq!(
            routed(&location, &journal, &["MSFT"], Fallback::Auto).0,
            pairs(&[("MSFT", "a.journal")])
        );
    }

    #[test]
    fn route_creates_the_prices_layout_only_for_a_click_on_a_journal_with_no_prices() {
        let (location, journal) = books("2026-01-01 x\n    a  1 AAPL\n    b\n", &[]);
        assert_eq!(
            routed(&location, &journal, &["AAPL", "MSFT"], Fallback::Default),
            (
                pairs(&[
                    ("AAPL", "+prices/AAPL.prices"),
                    ("MSFT", "+prices/MSFT.prices")
                ]),
                true
            )
        );
        assert_eq!(
            routed(&location, &journal, &["AAPL"], Fallback::Auto),
            (vec![], false),
            "the updater never makes the first-file decision"
        );
        assert_eq!(
            routed(
                &location,
                &journal,
                &["AAPL"],
                Fallback::Chosen("main.journal")
            ),
            (pairs(&[("AAPL", "main.journal")]), false),
            "a named file is the user's decision"
        );
    }

    /// `prices/` holding files the journal does not read, or `prices` being a
    /// file: never written into, never included.
    #[test]
    fn route_never_adopts_a_prices_directory_the_journal_does_not_read() {
        for (name, text) in [
            ("prices/AAPL.prices", "; notes\n"),
            ("prices", "; a file\n"),
        ] {
            let (location, journal) =
                books("2026-01-01 x\n    a  1 AAPL\n    b\n", &[(name, text)]);
            assert_eq!(
                routed(&location, &journal, &["AAPL"], Fallback::Default),
                (pairs(&[("AAPL", "main.journal")]), false),
                "{name}"
            );
        }
    }

    /// Two symbols whose names map to one file name, or differ only in case,
    /// get distinct files; an existing file of another commodity is skipped.
    #[test]
    fn route_numbers_a_new_file_whose_name_is_taken() {
        let (location, journal) = books(
            "include prices/*.prices\n",
            &[("prices/VTI.prices", "P 2026-06-01 BND $1\n")],
        );
        assert_eq!(
            routed(
                &location,
                &journal,
                &["A B", "A_B", "aapl", "AAPL", "VTI", "BND"],
                Fallback::Default
            )
            .0,
            pairs(&[
                ("A B", "+prices/A_B.prices"),
                ("AAPL", "+prices/AAPL.prices"),
                ("A_B", "+prices/A_B-2.prices"),
                ("BND", "prices/VTI.prices"),
                ("VTI", "+prices/VTI-2.prices"),
                ("aapl", "+prices/aapl-2.prices"),
            ])
        );
    }

    /// An empty file already at the name, read by the journal, is the
    /// symbol's home rather than a clash.
    #[test]
    fn route_adopts_an_empty_included_file_at_the_symbols_name() {
        let (location, journal) = books(
            "include prices/*.prices\n",
            &[("prices/AAPL.prices", "; AAPL\n")],
        );
        assert_eq!(
            routed(&location, &journal, &["AAPL"], Fallback::Auto),
            (pairs(&[("AAPL", "prices/AAPL.prices")]), false)
        );
    }

    #[test]
    fn price_counts_tallies_per_source_file() {
        let prices = vec![
            price_directive("2026-01-01", "AAPL", "/j/a.journal"),
            price_directive("2026-02-01", "AAPL", "/j/a.journal"),
            price_directive("2026-01-01", "VTI", "/j/b.journal"),
        ];
        let journal = Journal {
            source_name: "/j/main.journal".to_string(),
            source_files: vec![],
            data_files: vec![],
            transactions: vec![],
            time_transactions: Vec::new(),
            periodic_transactions: vec![],
            auto_rules: vec![],
            accounts: vec![],
            aliases: vec![],
            commodity_styles: vec![],
            commodity_tags: vec![],
            commodity_aliases: vec![],
            declared_commodities: vec![],
            assert_rules: vec![],
            findings: vec![],
            prices: prices.into(),
            default_commodity: None,
            decimal_mark: None,
            leading_comment: None,
        };
        let tally = price_counts(&journal);
        assert_eq!(tally.get(FsPath::new("/j/a.journal")), Some(&2));
        assert_eq!(tally.get(FsPath::new("/j/b.journal")), Some(&1));
        assert_eq!(tally.get(FsPath::new("/j/c.journal")), None);
    }

    fn fetched(text: &str, floor: u32) -> String {
        let quantity = fetched_quantity(Dec::parse(text, '.').unwrap(), floor);
        ledgeline_core::edit::render_amount(&Amount {
            commodity_as_written: None,
            commodity: CoreCommodity("$".to_string()),
            quantity,
            style: ledgeline_core::model::AmountStyle {
                precision: floor,
                ..default_dollar_style()
            },
            cost: None,
            lot: None,
        })
    }

    fn default_dollar_style() -> ledgeline_core::model::AmountStyle {
        crate::edit_api::infer_style(
            &ledgeline_core::parse::parse_journal("", "t").unwrap(),
            &CoreCommodity("$".to_string()),
            2,
        )
    }

    /// A fetched price keeps six significant digits, never fewer decimals
    /// than the base currency's own.
    #[test]
    fn a_fetched_price_keeps_its_significant_digits() {
        assert_eq!(fetched("0.99874", 2), "$0.99874", "a stablecoin");
        assert_eq!(fetched("0.9987040162086487", 2), "$0.998704");
        assert_eq!(fetched("0.00000358", 2), "$0.00000358", "a meme token");
        assert_eq!(fetched("61656.01", 2), "$61656.01", "bitcoin");
        assert_eq!(fetched("0.0412", 2), "$0.0412", "a penny stock");
        assert_eq!(fetched("366.8500061035", 2), "$366.85", "float noise");
        assert_eq!(
            fetched("228", 2),
            "$228.00",
            "padded to the base's decimals"
        );
        assert_eq!(fetched("228.1", 2), "$228.10");
        assert_eq!(fetched("1234.5678", 4), "$1234.5678", "a four-decimal base");
    }

    /// hledger reads at most ten decimals; a price is never written with more.
    #[test]
    fn a_fetched_price_never_has_more_decimals_than_hledger_reads() {
        assert_eq!(fetched("0.000000003581234", 2), "$0.0000000036");
        assert_eq!(fetched("0.00000000000001", 2), "$0.00");
    }

    #[test]
    fn significant_places_counts_past_the_leading_zeros() {
        assert_eq!(significant_places(Dec::new(6_165_601, 2)), 1);
        assert_eq!(significant_places(Dec::new(99_874, 5)), 6);
        assert_eq!(significant_places(Dec::new(358, 8)), 11);
        assert_eq!(significant_places(Dec::new(1_234_567, 0)), 0);
        assert_eq!(significant_places(Dec::new(0, 4)), 0);
        assert_eq!(significant_places(Dec::new(-412, 4)), 7);
    }

    #[test]
    fn round_to_places_is_a_no_op_when_already_short_enough() {
        assert_eq!(round_to_places(Dec::new(2280, 2), 2), Dec::new(2280, 2));
        assert_eq!(round_to_places(Dec::new(228, 0), 2), Dec::new(228, 0));
    }

    /// The exact bug this exists to fix: Yahoo's chart JSON round-trips a
    /// close through `f64` and yields a ten-decimal artifact instead of the
    /// two-decimal price a person would write.
    #[test]
    fn round_to_places_strips_a_binary_float_artifact() {
        assert_eq!(
            round_to_places(Dec::new(3_668_500_061_035, 10), 2),
            Dec::new(36685, 2)
        );
    }

    #[test]
    fn round_to_places_rounds_half_even() {
        // 2.125 at 2 places: the discarded digit is exactly half (5), and the
        // kept digit (2) is even, so it rounds DOWN to 2.12.
        assert_eq!(round_to_places(Dec::new(2125, 3), 2), Dec::new(212, 2));
        // 2.135: the kept digit (3) is odd, so the tie rounds UP to 2.14.
        assert_eq!(round_to_places(Dec::new(2135, 3), 2), Dec::new(214, 2));
    }

    #[test]
    fn round_to_places_rounds_up_past_the_midpoint() {
        assert_eq!(round_to_places(Dec::new(2287, 3), 2), Dec::new(229, 2));
    }

    #[test]
    fn round_to_places_is_total_past_the_i128_divisor() {
        // 10^39 has no `i128`; the unchecked `pow` panicked here.
        assert_eq!(round_to_places(Dec::new(i128::MAX, 41), 2), Dec::new(0, 2));
        assert_eq!(
            round_to_places(Dec::new(i128::MIN, u32::MAX), 0),
            Dec::new(0, 0)
        );
    }

    #[test]
    fn line_exists_matches_date_and_symbol_exactly() {
        let text = "P 2026-06-30 AAPL $228.00\nP 2026-06-30 VTI $268.90\n";
        assert!(line_exists(text, "2026-06-30", "AAPL", None, &[]));
        assert!(line_exists(text, "2026-06-30", "VTI", None, &[]));
        assert!(!line_exists(text, "2026-07-01", "AAPL", None, &[]));
        assert!(!line_exists(text, "2026-06-30", "TSLA", None, &[]));
    }

    #[test]
    fn line_exists_skips_an_optional_clock_time_token() {
        let text = "P 2026-06-30 12:00:00 AAPL $228.00\n";
        assert!(line_exists(text, "2026-06-30", "AAPL", None, &[]));
        assert!(line_exists(text, "2026-06-30", "AAPL", Some("$"), &[]));
    }

    /// The forms hledger reads beside the plain one: a quoted name with a
    /// space, and a date with slashes or no padding.
    #[test]
    fn line_exists_reads_quoted_names_and_other_date_forms() {
        let text = "P 2026-06-30 \"Green Fund\" $12.00\nP 2026/06/30 AAPL $228.00\nP 2026.7.1 VTI $268.90\n";
        assert!(line_exists(text, "2026-06-30", "Green Fund", None, &[]));
        assert!(line_exists(
            text,
            "2026-06-30",
            "Green Fund",
            Some("$"),
            &[]
        ));
        assert!(!line_exists(text, "2026-06-30", "Green", None, &[]));
        assert!(line_exists(text, "2026-06-30", "AAPL", None, &[]));
        assert!(line_exists(text, "2026-07-01", "VTI", None, &[]));
    }

    /// A price that is commented out is not on record.
    #[test]
    fn line_exists_skips_a_comment_block() {
        let text = "comment\nP 2026-06-30 AAPL $228.00\nend comment\nP 2026-06-30 VTI $268.90\n";
        assert!(!line_exists(text, "2026-06-30", "AAPL", None, &[]));
        assert!(line_exists(text, "2026-06-30", "VTI", None, &[]));
    }

    #[test]
    fn line_exists_is_false_on_an_empty_file() {
        assert!(!line_exists("", "2026-06-30", "AAPL", None, &[]));
    }

    /// A rate's commodity may be priced in two currencies on one date: with
    /// a target, only a line in that one counts, wherever its symbol sits.
    #[test]
    fn line_exists_with_a_target_reads_the_amounts_commodity() {
        let text = "P 2026-06-30 $ ₹85.25\nP 2026-06-30 $ 0.92 EUR ; from the bank\n\
                    P 2026-06-30 € $1,100.5\n";
        assert!(line_exists(text, "2026-06-30", "$", Some("₹"), &[]));
        assert!(line_exists(text, "2026-06-30", "$", Some("EUR"), &[]));
        assert!(!line_exists(text, "2026-06-30", "$", Some("€"), &[]));
        assert!(line_exists(text, "2026-06-30", "€", Some("$"), &[]));
        assert!(!line_exists(text, "2026-06-30", "€", Some("₹"), &[]));
        assert!(line_exists(
            "P 2026-06-30 € 1.08\n",
            "2026-06-30",
            "€",
            Some(""),
            &[]
        ));
    }

    /// An `alias:` symbol is its canonical commodity on either side of a
    /// line; a spelling the books do not alias stays its own commodity.
    #[test]
    fn line_exists_reads_a_commodity_alias_as_its_canonical_commodity() {
        let aliases = [CommodityAlias {
            commodity: Commodity("USD".to_string()),
            symbol: "$".to_string(),
            quantity: None,
        }];
        let text = "P 2026-06-30 € $1.08\nP 2026-06-30 $ £0.79\n";
        assert!(line_exists(text, "2026-06-30", "€", Some("USD"), &aliases));
        assert!(line_exists(text, "2026-06-30", "USD", Some("£"), &aliases));
        assert!(!line_exists(text, "2026-06-30", "€", Some("USD"), &[]));
        assert!(!line_exists(text, "2026-06-30", "USD", Some("£"), &[]));
        assert!(!line_exists(
            "P 2026-06-30 € USD 1.08\n",
            "2026-06-30",
            "€",
            Some("$"),
            &[]
        ));
    }

    #[test]
    fn a_rate_is_refused_when_yahoo_answers_in_another_currency() {
        let pair = RatePair {
            currency: Commodity("€".to_string()),
            to: Commodity("$".to_string()),
            from_iso: "EUR".to_string(),
            to_iso: "USD".to_string(),
        };
        assert_eq!(
            rate_verdict(&pair, "EURUSD=X", Some("USD")),
            Verdict::Accept
        );
        assert_eq!(rate_verdict(&pair, "EURUSD=X", None), Verdict::Accept);
        for other in ["EUR", "USd", "dollars"] {
            assert!(
                matches!(
                    rate_verdict(&pair, "EURUSD=X", Some(other)),
                    Verdict::Refuse(_)
                ),
                "{other}"
            );
        }
    }

    fn insert(text: &str, lines: &[(&str, &str)]) -> String {
        insert_price_lines(text, lines.iter().copied())
    }

    #[test]
    fn a_file_with_no_price_lines_is_appended_to() {
        assert_eq!(
            insert("; prices\n", &[("2026-07-01", "P 2026-07-01 AAPL $228.00")]),
            "; prices\nP 2026-07-01 AAPL $228.00\n"
        );
        assert_eq!(
            insert("", &[("2026-07-01", "P 2026-07-01 AAPL $228.00")]),
            "P 2026-07-01 AAPL $228.00\n"
        );
    }

    /// The last line had no newline: one is added before the new line, and
    /// the file ends with one after.
    #[test]
    fn inserting_after_a_last_line_with_no_newline_adds_one() {
        assert_eq!(
            insert(
                "P 2026-06-01 AAPL $220.00",
                &[("2026-07-01", "P 2026-07-01 AAPL $228.00")]
            ),
            "P 2026-06-01 AAPL $220.00\nP 2026-07-01 AAPL $228.00\n"
        );
    }

    #[test]
    fn a_line_goes_into_the_middle_after_its_date_group() {
        let text = "\
P 2026-06-01 AAPL $220.00
P 2026-06-08 AAPL $221.00
P 2026-06-08 VTI $260.00
P 2026-06-15 AAPL $222.00
";
        assert_eq!(
            insert(
                text,
                &[
                    ("2026-06-08", "P 2026-06-08 MSFT $400.00"),
                    ("2026-06-10", "P 2026-06-10 AAPL $221.50"),
                ]
            ),
            "\
P 2026-06-01 AAPL $220.00
P 2026-06-08 AAPL $221.00
P 2026-06-08 VTI $260.00
P 2026-06-08 MSFT $400.00
P 2026-06-10 AAPL $221.50
P 2026-06-15 AAPL $222.00
"
        );
    }

    /// Older than everything: before the first `P` line, after the header
    /// comment and blank line, which stay where they are.
    #[test]
    fn a_line_older_than_every_price_goes_before_the_first() {
        let text = "; Market prices.\n\nP 2026-06-08 AAPL $221.00\n";
        assert_eq!(
            insert(text, &[("2026-05-29", "P 2026-05-29 AAPL $219.00")]),
            "; Market prices.\n\nP 2026-05-29 AAPL $219.00\nP 2026-06-08 AAPL $221.00\n"
        );
    }

    /// Newer than everything: after the last `P` line — before a trailing
    /// comment that follows it, which stays last.
    #[test]
    fn a_line_newer_than_every_price_goes_after_the_last() {
        let text = "P 2026-06-08 AAPL $221.00\n\n; end of prices\n";
        assert_eq!(
            insert(text, &[("2026-07-01", "P 2026-07-01 AAPL $228.00")]),
            "P 2026-06-08 AAPL $221.00\nP 2026-07-01 AAPL $228.00\n\n; end of prices\n"
        );
    }

    /// An out-of-order file is not sorted: the new line goes after the LAST
    /// line dated on or before it, scanning from the end, and every existing
    /// line, comment and blank line stays put.
    #[test]
    fn an_out_of_order_file_is_left_alone_and_scanned_from_the_end() {
        let text = "\
P 2026-06-01 AAPL $220.00
; mid-file note

P 2026-06-20 AAPL $225.00
P 2026-06-05 AAPL $221.00
P 2026-06-30 AAPL $228.00
";
        assert_eq!(
            insert(text, &[("2026-06-10", "P 2026-06-10 AAPL $223.00")]),
            "\
P 2026-06-01 AAPL $220.00
; mid-file note

P 2026-06-20 AAPL $225.00
P 2026-06-05 AAPL $221.00
P 2026-06-10 AAPL $223.00
P 2026-06-30 AAPL $228.00
"
        );
    }

    #[test]
    fn crlf_files_stay_crlf() {
        assert_eq!(
            insert(
                "P 2026-06-01 AAPL $220.00\r\nP 2026-06-30 AAPL $228.00\r\n",
                &[("2026-06-15", "P 2026-06-15 AAPL $224.00")]
            ),
            "P 2026-06-01 AAPL $220.00\r\nP 2026-06-15 AAPL $224.00\r\nP 2026-06-30 AAPL $228.00\r\n"
        );
    }

    /// A `P` line inside a comment block, or indented, is not a price.
    #[test]
    fn commented_and_indented_price_lines_are_not_anchors() {
        let text = "\
P 2026-06-01 AAPL $220.00
comment
P 2026-06-30 AAPL $999.00
end comment
2026-06-02 note
    P 2026-06-29 is not a directive  ; posting comment
";
        let out = insert(text, &[("2026-07-01", "P 2026-07-01 AAPL $228.00")]);
        assert!(
            out.starts_with("P 2026-06-01 AAPL $220.00\nP 2026-07-01 AAPL $228.00\ncomment\n"),
            "{out}"
        );
    }

    #[test]
    fn price_line_dates_are_normalised_for_comparison() {
        assert_eq!(
            price_line_date("P 2026/6/3 AAPL $1").as_deref(),
            Some("2026-06-03")
        );
        assert_eq!(
            price_line_date("P\t2026.06.30 12:00 AAPL $1").as_deref(),
            Some("2026-06-30")
        );
        assert_eq!(price_line_date("Price list"), None);
        assert_eq!(price_line_date(" P 2026-06-30 AAPL $1"), None);
        assert_eq!(price_line_date("P AAPL $1"), None);
    }
}
