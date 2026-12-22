// The monthly equivalent the list shows beside a rule that is not monthly:
// `~ every 2 weeks  $4,000.00  ≈ $8,666.67/mo`.
//
// "Every 2 weeks" is 26 times a year, not 24, and a reader comparing it with a
// monthly bill, or with a report's monthly column, is off by a month's pay if
// they assume twice a month. The count and the figure are the engine's
// (`Projection.rates`), which expands the period exactly as the forecast does;
// this module only words them. Pure, so the wording is tested without a mount.

import type {AmountStyle} from "#lib/domain/types.js";
import {amountText} from "./entryText";
import type {LineRate} from "./types";

/** The pill-sized text and the sentence behind it. */
export interface MonthlyEquivalent {
    /** `≈ $8,666.67/mo`. */
    label: string;
    /** `26 times a year: about $8,666.67 a month.` The hover text, and what a screen reader reads. */
    sentence: string;
}

/** `Once`, `Twice`, `26 times`: the start of a sentence. */
function timesAYear(fires: number): string {
    if (fires === 1) return "Once";
    if (fires === 2) return "Twice";
    return `${fires.toLocaleString("en-US")} times`;
}

/**
 * The equivalent for one line, or null when there is nothing to add: no rate
 * yet (before the first run, or a line added since), a period that never
 * fires, or a rule that is already monthly (12 a year).
 */
export function monthlyEquivalent(rate: LineRate | undefined, commodity: string, styles: ReadonlyMap<string, AmountStyle>): MonthlyEquivalent | null {
    if (rate === undefined || rate.firesPerYear === 0 || rate.firesPerYear === 12) return null;
    const perMonth = amountText(commodity, rate.perMonth, styles);
    return {label: `≈ ${perMonth}/mo`, sentence: `${timesAYear(rate.firesPerYear)} a year: about ${perMonth} a month.`};
}

/** A rule's rates by line id. `rates` is the whole run's; only `group`'s are kept. */
export function ratesOf(rates: readonly LineRate[], group: string): ReadonlyMap<string, LineRate> {
    return new Map(rates.filter((rate) => rate.group === group).map((rate) => [rate.line, rate]));
}
