// Exact decimal money math. Non-negotiable: money is NEVER accumulated
// as floats. `Dec` is a scaled bigint built from hledger's decimalMantissa /
// decimalPlaces; rounding happens only in formatDec at display time.
// Pure TS: no Svelte/DOM imports.

import type {Amount} from "./types";

// The exact-decimal core is shared (`#ui/money/dec`); re-exported under the
// names this module always had.
export {add, cmp, dec, isZero, mul, neg, sub, toNumber, type Dec} from "#ui/money/dec.js";
import {add, isZero, neg, type Dec} from "#ui/money/dec.js";
// Rounding and formatting are shared too (`#ui/money/format`: the
// shared xlsx export rounds with them).
export {displayPlaces, formatDec, MAX_DISPLAY_DECIMALS, MAX_QUANTITY_DECIMALS, roundTo} from "#ui/money/format.js";
import {formatDec, MAX_DISPLAY_DECIMALS} from "#ui/money/format.js";

/** Multi-commodity amount: commodity symbol → exact quantity. */
export type MixedAmount = Map<string, Dec>;

/** Commodity-wise sum; zero entries are dropped from the result. */
export function maAdd(a: MixedAmount, b: MixedAmount): MixedAmount {
    const out = new Map(a);
    for (const [commodity, qty] of b) {
        const prev = out.get(commodity);
        out.set(commodity, prev === undefined ? qty : add(prev, qty));
    }
    for (const [commodity, qty] of out) {
        if (isZero(qty)) out.delete(commodity);
    }
    return out;
}

export function maNeg(a: MixedAmount): MixedAmount {
    const out: MixedAmount = new Map();
    for (const [commodity, qty] of a) out.set(commodity, neg(qty));
    return out;
}

export function maIsZero(a: MixedAmount): boolean {
    for (const qty of a.values()) {
        if (!isZero(qty)) return false;
    }
    return true;
}

/**
 * Every commodity mentioned, MOST-USED FIRST, ties alphabetical.
 *
 * "Most used" counts the amounts that MENTION a commodity, not the magnitudes
 * in it: a journal holding one $5,000,000 balance and forty €3 ones is mostly a
 * euro journal, and this is what a currency selector should open on and what a
 * single-commodity chart should plot.
 *
 * Three surfaces had each written this tally out — the currency selector on
 * Balances, the one on Insights, and the projection charts' pick of what to
 * draw. Taking an `Iterable` rather than an array is what lets the third pass a
 * generator over five separate series without materialising them.
 *
 * The order is TOTAL: the alphabetical tiebreak means the answer does not
 * depend on the order the amounts arrived in, so a reload cannot change which
 * commodity a chart opens on.
 */
export function rankCommodities(amounts: Iterable<MixedAmount>): string[] {
    const counts = new Map<string, number>();
    for (const amount of amounts) {
        for (const commodity of amount.keys()) counts.set(commodity, (counts.get(commodity) ?? 0) + 1);
    }
    return [...counts.entries()].sort(([aName, aCount], [bName, bCount]) => bCount - aCount || (aName < bName ? -1 : 1)).map(([name]) => name);
}

/**
 * The commodity a chart of ONE commodity draws: the money most of its accounts
 * hold, ties to the one most figures are in (`rankCommodities`, so still total).
 *
 * The rule Home and Insights lead with, so a rupee book that moves dollars
 * between its own accounts more often than anything else still charts rupees,
 * and a brokerage full of share figures never out-votes the cash beside it.
 * Only a commodity some figure is in can lead: a chart cannot draw the rest.
 * With no money among the accounts (or `money` empty: an older engine), the
 * commodity most figures are in. Undefined when there are no figures at all.
 *
 * `accounts` is each account's figures, an account counted once per commodity
 * it holds a non-zero amount of; `figures` is every figure the chart could
 * draw; `money` is the journal's (`journal.money`).
 */
export function leadCommodity(accounts: Iterable<Iterable<MixedAmount>>, figures: Iterable<MixedAmount>, money: ReadonlySet<string>): string | undefined {
    const ranked = rankCommodities(figures);
    const drawable = new Set(ranked);
    const held = new Map<string, number>();
    for (const account of accounts) {
        const holds = new Set<string>();
        for (const amount of account) {
            for (const [commodity, qty] of amount) if (money.has(commodity) && !isZero(qty) && drawable.has(commodity)) holds.add(commodity);
        }
        for (const commodity of holds) held.set(commodity, (held.get(commodity) ?? 0) + 1);
    }
    const [lead] = [...held.entries()].sort(([a, aCount], [b, bCount]) => bCount - aCount || ranked.indexOf(a) - ranked.indexOf(b));
    return lead?.[0] ?? ranked[0];
}

/**
 * Format qty + commodity honoring side/spacing/precision/groups, e.g.
 * "$-1,234.56" or "45,00 EUR". Money-capped by default; pass
 * MAX_QUANTITY_DECIMALS for an amount that is a unit count, not money.
 */
export function formatAmount(a: Amount, maxDecimals: number = MAX_DISPLAY_DECIMALS): string {
    const num = formatDec(a.qty, a.style, maxDecimals);
    if (a.commodity === "") return num;
    const space = a.style.spaced ? " " : "";
    return a.style.side === "L" ? a.commodity + space + num : num + space + a.commodity;
}
