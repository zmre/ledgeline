// Stock price updates (a Rust port of the user's own
// `update-prices.sh`, generalized to any hledger journal): the Holdings tab's
// "Update prices" button.
//
// Every field mirrors `ledgeline-server/src/prices_api.rs`'s wire types.
//
// A relative import, not the `#lib/domain/money.js` alias: this file lives in
// `lib/holdings/`, whose purity test (`purity.test.ts`) requires engine
// sources to use only relative imports.

import type {Dec} from "../domain/money";

/** One currently-held symbol a quote will be fetched for. */
export interface PriceSymbol {
    /** The hledger commodity symbol. */
    symbol: string;
    /** The ticker it is looked up as on Yahoo Finance: the commodity's `yahoo:` tag, else the symbol itself. */
    yahooTicker: string;
}

/** One file that holds (or could hold) prices, or, after an update, one a price went to. */
export interface PricesFile {
    journalId: string;
    label: string;
    writable: boolean;
    priceCount: number;
}

/** Where one symbol's next price goes. */
export interface PriceRoute {
    symbol: string;
    /** The file's handle (`prices/AAPL.prices`), whether or not it exists yet. */
    journalId: string;
    /** The file does not exist yet; the update creates it. */
    create: boolean;
}

/**
 * How the engine's last automatic price run ended (`RunOutcome` in
 * `auto_prices.rs`).
 *  - `updated`: new `P` lines were written (`lastAdded` of them).
 *  - `up-to-date`: the journal already had what it wanted; nothing was fetched.
 *  - `nothing-new`: fetched, but nothing new came back (a holiday, a delisted ticker).
 *  - `no-prices-file`: no file holds prices yet (and there is no `prices/` include), so nothing was done.
 *  - `rate-limited`: Yahoo asked it to slow down; see `backoffUntil`.
 *  - `conflict`: the file changed while it was writing; the next run retries.
 *  - `failed`: a fetch or the write failed; the next run retries.
 */
export type AutoPricesOutcome = "updated" | "up-to-date" | "nothing-new" | "no-prices-file" | "rate-limited" | "conflict" | "failed";

export const AUTO_PRICES_OUTCOMES: readonly AutoPricesOutcome[] = [
    "updated",
    "up-to-date",
    "nothing-new",
    "no-prices-file",
    "rate-limited",
    "conflict",
    "failed",
];

/** `GET /api/prices/status`'s `auto`: the background updater's state. Times are Unix seconds. */
export interface AutoPricesStatus {
    /** The effective `autoPrices` setting for this ledger. */
    enabled: boolean;
    /** When the last run that did anything finished, or null if none has yet. */
    lastRun: number | null;
    lastOutcome: AutoPricesOutcome | null;
    /** How many `P` lines that run wrote. */
    lastAdded: number;
    /** Until when automatic runs are paused after a rate limit, or null. */
    backoffUntil: number | null;
}

/**
 * One of the books' currencies other than `PricesStatus.ratesIn`, which
 * Settings → Prices offers an exchange rate for. Only books with two or more
 * currencies have any.
 */
export interface PriceRate {
    /** The currency as the books write it (`€`). */
    commodity: string;
    /** Its ISO code (`EUR`), when Ledgeline knows it. */
    code: string | null;
    /** The effective `exchangeRates` setting names it. */
    ticked: boolean;
    /** What its `P` lines price, and what in: `€` and `$` for `P DATE € $1.08`. Null with a `note`. */
    from: string | null;
    to: string | null;
    /** The Yahoo Finance ticker its rate is looked up as (`EURUSD=X`). Null with a `note`. */
    yahooTicker: string | null;
    /** The last date on or before today it was held or used: today while an account holds it. Null: never. */
    lastHeld: string | null;
    /** Held or used on or after the latest completed close, so Update prices fetches it when ticked. */
    due: boolean;
    /** The file its next rate goes to, whether or not it exists yet; null when an update has nowhere to write. */
    journalId: string | null;
    /** That file does not exist yet; the update creates it. */
    create: boolean;
    /** Why no rate can be fetched for it (no currency code, say). */
    note: string | null;
}

/** `GET /api/prices/status`. */
export interface PricesStatus {
    editable: boolean;
    /** The commodity fetched prices are recorded in. */
    quoteCommodity: string;
    symbols: PriceSymbol[];
    /** Where each symbol's next price goes; empty when an update has nowhere to write. */
    routes: PriceRoute[];
    /** Every file already holding prices, most first; with none, the files a first price could go to. */
    files: PricesFile[];
    auto: AutoPricesStatus;
    /** The books' most-used currency, which exchange rates are priced in unless the books already price a currency another way. Null with fewer than two currencies. */
    ratesIn: string | null;
    /** The books' other currencies, most used first. Empty with fewer than two currencies. */
    rates: PriceRate[];
}

/**
 * What happened to one symbol during an update — the structured equivalent of
 * what the bash scripts printed per symbol.
 *
 * `refused`: Yahoo answered, but nothing was written because the answer can't
 * be recorded as asked: a coin-tagged commodity's ticker that is not a coin, a
 * rate that is not the pair asked for, or a price Yahoo names no currency for
 * (Ledgeline won't guess one). `warning` says which.
 */
export type PriceOutcome = "updated" | "duplicate" | "not-found" | "fetch-error" | "refused";

export interface PriceResult {
    symbol: string;
    yahooTicker: string;
    outcome: PriceOutcome;
    /** The file the price was written to (`updated`) or already in (`duplicate`). */
    journalId: string | null;
    /** Present for `updated` and `duplicate`. */
    date: string | null;
    /** Present for `updated` and `duplicate`. */
    price: Dec | null;
    /**
     * The commodity `price` is in, when it is not the Holdings base: `EUR`
     * for SAP.DE in a `$` book, `£` for a London stock. Null is the base.
     */
    commodity: string | null;
    /** What Yahoo says it priced ("Bitcoin USD"), when it says. */
    name: string | null;
    /** An exchange rate, not a security's price: `symbol` (a currency) priced in `commodity`. */
    rate: boolean;
    /**
     * Something to tell the user about this symbol: priced as
     * something other than the coin its symbol suggests, refused for that
     * reason, or its ticker could not be chosen as asked.
     */
    warning: string | null;
}

/** `POST /api/prices/update`. */
export interface PricesUpdateResponse {
    /** Every file a price went to (or was already in), as it is now. */
    files: PricesFile[];
    results: PriceResult[];
    /** The `include` line appended to the main journal when this update created the `prices/` layout. */
    includedAs: string | null;
}

/**
 * One intraday quote the engine holds in memory. Never written to a file; a
 * `live=1` read is what values with it.
 */
export interface IntradayQuote {
    symbol: string;
    /** Display-boundary number: the page never computes with it, the engine does. */
    price: number;
    /** Unix seconds of the quote (the exchange's, delayed). */
    time: number;
    /** null when Yahoo named none. */
    currency: string | null;
}

/** `POST /api/prices/intraday`. */
export interface IntradayResponse {
    quotes: IntradayQuote[];
    /** Symbols not asked this round (quoted in the last 15 minutes, or cut off by a rate limit). */
    skipped: string[];
    /** Yahoo asked the engine to slow down: saved prices stand until the backoff passes. */
    rateLimited: boolean;
}
