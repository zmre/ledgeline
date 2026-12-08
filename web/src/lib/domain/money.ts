// Exact decimal money math (WP-02). Non-negotiable: money is NEVER accumulated
// as floats. `Dec` is a scaled bigint built from hledger's decimalMantissa /
// decimalPlaces; rounding happens only in formatDec at display time.
// Pure TS: no Svelte/DOM imports.

import type {Amount} from "./types";

// The exact-decimal core is shared (`#ui/money/dec`); re-exported under the
// names this module always had.
export {add, cmp, dec, isZero, mul, neg, sub, toNumber, type Dec} from "#ui/money/dec.js";
import {add, isZero, neg, type Dec} from "#ui/money/dec.js";
// Rounding and formatting are shared too (`#ui/money/format`, plan 57 R6: the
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
