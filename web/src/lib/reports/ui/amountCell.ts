// One valued amount → one figure plus footnotes.
//
// Extracted from `balanceSheetRows.ts` when the income statement needed the
// identical treatment. It is not a formatting nicety, it is the rule both
// grouped statements rest on: every line is valued into ONE base commodity, so
// a cell has exactly one number in it, and whatever the valuation could NOT
// convert (a holding with no `P` directive) is demoted to a small secondary
// line rather than stacked as a second balance in the same cell.
//
// The alternative — one `<div>` per commodity, which is what `formatTotals`
// did — puts three numbers in the space of one and is what made those tables
// unreadable. Dropping the leftovers instead would be worse: "unpriced
// commodities are surfaced, never silently dropped" is the rule the whole
// redesign rests on.

import type {MixedAmount} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import {fmt, shownSign, styleOf} from "#lib/format/amounts.js";
import {extras as nonBaseLines, fmtBase} from "./insights/format";

export interface AmountCell {
    /** The headline figure. A real formatted zero ("$0.00") when the amount has no base part. */
    text: string;
    /** Whether `text` is negative — the caller paints it `text-error-text`. */
    negative: boolean;
    /** Non-base commodities, formatted, sorted, zeroes dropped. */
    extras: string[];
}

/**
 * `base` may be null: a report as recorded in several commodities has no one
 * base, and there is then no figure to promote. Rather than invent one, the
 * commodity that comes first in `order` (the report's `commodities.present`,
 * most used first) becomes the headline, then the rest in that order, then any
 * it doesn't list in sort order — deterministic, and honest that nothing was
 * converted. Rupees lead a rupee book's net income, not its 500 reward points.
 */
export function amountCell(ma: MixedAmount, base: string | null, styles: ReadonlyMap<string, AmountStyle>, order: readonly string[] = []): AmountCell {
    if (base !== null) {
        const qty = ma.get(base);
        return {
            text: fmtBase(ma, base, styles),
            negative: qty !== undefined && shownSign(qty, styleOf(styles, base)) < 0,
            extras: nonBaseLines(ma, base, styles),
        };
    }
    const rank = (commodity: string): number => {
        const at = order.indexOf(commodity);
        return at === -1 ? order.length : at;
    };
    const sorted = [...ma.entries()].filter(([, qty]) => qty.m !== 0n).sort(([a], [b]) => rank(a) - rank(b) || (a < b ? -1 : a > b ? 1 : 0));
    if (sorted.length === 0) return {text: "0", negative: false, extras: []};
    const [commodity, qty] = sorted[0];
    return {
        text: fmt(commodity, qty, styles),
        negative: shownSign(qty, styleOf(styles, commodity)) < 0,
        extras: sorted.slice(1).map(([c, q]) => fmt(c, q, styles)),
    };
}
