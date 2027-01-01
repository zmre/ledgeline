// Where the Activity chart's bars go. Pure TS: no Svelte/DOM imports.

import type {ChartBars} from "#lib/journalView/types.js";

/** One bar's place in its track, in percent of the track's width. */
export interface BarSpan {
    readonly left: number;
    readonly width: number;
}

/** The scale the bars share: from the lowest value to the highest, always with zero on it. */
export interface BarScale {
    /** Where zero is, in percent: 0 unless a bar goes left. */
    readonly zero: number;
    readonly span: (value: number) => BarSpan;
}

export function barScale(values: readonly number[]): BarScale {
    const low = Math.min(0, ...values);
    const reach = Math.max(0, ...values) - low;
    const at = (value: number): number => (reach === 0 ? 0 : ((value - low) / reach) * 100);
    return {
        zero: at(0),
        span: (value) => ({left: at(Math.min(0, value)), width: at(Math.max(0, value)) - at(Math.min(0, value))}),
    };
}

/** What a bar is called. */
export function barName(name: string | null, by: string): string {
    if (name === null) return by === "payee" ? "(no payee)" : "(no tag)";
    return name === "" ? "(no value)" : name;
}

/** What the folded bars are called: "Other (37 payees)". */
export const otherName = (count: number, by: string): string => `Other (${count} ${by === "payee" ? "payees" : "values"})`;

/**
 * A value's part of the total, or null when there are no parts: with a bar
 * below zero the rest come to more than the whole.
 */
export function partOf({total, rows, rest}: ChartBars): (value: number) => string | null {
    if ([...rows, ...rest].some((bar) => bar.value < 0)) return () => null;
    return (value) => {
        const percent = (value / total.value) * 100;
        return percent < 1 ? "<1%" : `${Math.round(percent)}%`;
    };
}
