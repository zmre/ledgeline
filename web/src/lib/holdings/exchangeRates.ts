// Exchange rates beside stock prices: which ticked currencies the "Update
// prices" button fetches now, whether it has anything to do at all, the
// words for its summary, and the words Settings → Prices uses for each
// currency. The engine decides everything (`fx_rates.rs`); this only reads
// the status and results it answers.
//
// Pure, so every wording is unit-tested. Relative imports only
// (`purity.test.ts`).

import type {PriceRate, PriceResult, PricesStatus} from "./pricesTypes";

/**
 * The ticked currencies Update prices fetches a rate for now: held or used
 * since the latest close, with a ticker and a file to write to.
 */
export function ratesDue(status: PricesStatus): PriceRate[] {
    return status.rates.filter((rate) => rate.ticked && rate.due && rate.yahooTicker !== null && rate.journalId !== null);
}

/** Whether Update prices has anything to do: a held stock with somewhere to write, or a ticked rate that is due. */
export function canUpdatePrices(status: PricesStatus): boolean {
    if (!status.editable) return false;
    return (status.symbols.length > 0 && status.routes.length > 0) || ratesDue(status).length > 0;
}

const counted = (n: number, one: string, many: string): string => `${n} ${n === 1 ? one : many}`;

const UNAVAILABLE: ReadonlySet<PriceResult["outcome"]> = new Set(["not-found", "fetch-error", "refused"]);

/**
 * The summary's first line: "1 price and 1 exchange rate updated, 2 already
 * current, 1 unavailable." Rates are counted apart from prices, and named
 * only when there are any, so a book without them reads as before.
 */
export function updateSummary(results: readonly PriceResult[]): string {
    const prices = results.filter((r) => !r.rate && r.outcome === "updated").length;
    const rates = results.filter((r) => r.rate && r.outcome === "updated").length;
    const duplicate = results.filter((r) => r.outcome === "duplicate").length;
    const missing = results.filter((r) => UNAVAILABLE.has(r.outcome)).length;
    const parts = [...(prices > 0 ? [counted(prices, "price", "prices")] : []), ...(rates > 0 ? [counted(rates, "exchange rate", "exchange rates")] : [])];
    const onlyRates = results.length > 0 && results.every((r) => r.rate);
    const head = parts.length > 0 ? parts.join(" and ") : onlyRates ? "0 exchange rates" : "0 prices";
    return `${head} updated${duplicate > 0 ? `, ${duplicate} already current` : ""}${missing > 0 ? `, ${missing} unavailable` : ""}.`;
}

/** How a result is named in the summary's lists: the stock's symbol, or "€ rate" for an exchange rate. */
export function resultLabel(result: PriceResult): string {
    return result.rate ? `${result.symbol} rate` : result.symbol;
}

/**
 * What Settings says a currency's rate is fetched as: "€ in $, as EURUSD=X",
 * or the engine's reason it can't be fetched.
 */
export function ratePair(rate: PriceRate): string {
    if (rate.from === null || rate.to === null || rate.yahooTicker === null) return rate.note ?? "No rate can be fetched for it.";
    return `${rate.from} in ${rate.to}, as ${rate.yahooTicker}`;
}

/**
 * When the currency was last held or used, as Settings shows it: "in use"
 * while Update prices would fetch it, else the last date, else never.
 */
export function rateUse(rate: PriceRate): string {
    if (rate.due) return "in use";
    return rate.lastHeld === null ? "never held or used" : `last held or used ${rate.lastHeld}`;
}
