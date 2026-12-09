// Display rounding and formatting of exact decimals, shared by the SPAs (plan
// 57 R6; it lived in Ledgeline's `domain/money.ts`, which re-exports it). Pure
// TS: no Svelte/DOM imports.

import {pow10, rescale, type Dec} from "./dec.js";

/** How hledger writes a commodity's amounts. */
export interface AmountStyle {
    side: "L" | "R";
    spaced: boolean;
    precision: number;
    decimalPoint: string;
    /** [separator, group sizes right-to-left; last size repeats] */
    digitGroups: [string, number[]] | null;
}

/**
 * Round half-away-from-zero to `p` decimal places (rescales up exactly when
 * p >= d.p). DISPLAY ONLY — exported so export boundaries (xlsx) can round the
 * exact Dec themselves instead of letting a consumer re-round a float.
 */
export function roundTo(d: Dec, p: number): Dec {
    if (p >= d.p) return rescale(d, p);
    const divisor = pow10(d.p - p);
    const quotient = d.m / divisor;
    const remainder = d.m % divisor;
    const absRemainderTwice = (remainder < 0n ? -remainder : remainder) * 2n;
    if (absRemainderTwice >= divisor) {
        return {m: quotient + (d.m < 0n ? -1n : 1n), p};
    }
    return {m: quotient, p};
}

/** Group integer digits right-to-left; the last group size repeats (hledger semantics). */
function groupDigits(intDigits: string, [separator, sizes]: [string, number[]]): string {
    if (sizes.length === 0) return intDigits;
    const groups: string[] = [];
    let rest = intDigits;
    let i = 0;
    while (rest.length > 0) {
        const size = sizes[Math.min(i, sizes.length - 1)];
        if (size <= 0 || rest.length <= size) {
            groups.push(rest);
            break;
        }
        groups.push(rest.slice(-size));
        rest = rest.slice(0, -size);
        i += 1;
    }
    return groups.reverse().join(separator);
}

/**
 * Display cap for MONEY: never render more than two decimal places, whatever
 * the wire style or Dec precision says. Exact Decs keep full precision
 * internally; only formatting rounds.
 *
 * This is a rule about MONEY specifically, whose unit of account is the cent —
 * a third decimal on a balance is noise. It is NOT a rule about numbers in
 * general: a unit count (0.00123456 BTC) and a per-unit rate are not amounts of
 * money, and rounding them to cents is what makes them read as `0`. Callers
 * that format a non-money quantity pass MAX_QUANTITY_DECIMALS instead.
 */
export const MAX_DISPLAY_DECIMALS = 2;

/**
 * Display cap for NON-money quantities: unit/share counts and per-unit rates,
 * whose unit of account is whatever the journal wrote, not the cent.
 *
 * 8 places is the finest subdivision in wide use (a satoshi is 1e-8 BTC) and
 * still bounds a table column's width; below it the journal's own precision is
 * the real limit, since `displayPlaces` never asks for more places than the
 * value has.
 */
export const MAX_QUANTITY_DECIMALS = 8;

/**
 * How many decimal places to render `d` at: `min(precision, maxDecimals)`,
 * with one exception.
 *
 * Rounding may COMPRESS a number; it must never DELETE one. When the cap would
 * round a non-zero value to a string of zeros — a $0.00012345 price rendered
 * "0.00", a 0.00123456 BTC balance rendered "0" — the places are relaxed to the
 * value's own precision, bounded by MAX_QUANTITY_DECIMALS. The relaxation only
 * applies if it actually reveals a digit, so a value below 1e-8 keeps the short
 * styled zero rather than printing a row of zeros.
 *
 * Blast radius is exactly that exception: for every value that already renders
 * as something other than zero, this returns `min(precision, maxDecimals)` —
 * the pre-existing behaviour, unchanged.
 */
export function displayPlaces(d: Dec, precision: number, maxDecimals: number = MAX_DISPLAY_DECIMALS): number {
    const places = Math.max(0, Math.min(precision, maxDecimals));
    if (d.m === 0n || roundTo(d, places).m !== 0n) return places;
    const relaxed = Math.min(d.p, MAX_QUANTITY_DECIMALS);
    return relaxed > places && roundTo(d, relaxed).m !== 0n ? relaxed : places;
}

/**
 * Format a Dec per style. Rounding (see `displayPlaces`) happens HERE only.
 *
 * The engine carries a port (crates/ledgeline-core/src/display.rs); both are
 * held to fixtures/display-format/cases.json (displayFormat.golden.test.ts), so
 * a change here must be regenerated into that golden and matched in Rust.
 */
export function formatDec(d: Dec, style: AmountStyle, maxDecimals: number = MAX_DISPLAY_DECIMALS): string {
    const rounded = roundTo(d, displayPlaces(d, style.precision, maxDecimals));
    const negative = rounded.m < 0n;
    const digits = (negative ? -rounded.m : rounded.m).toString().padStart(rounded.p + 1, "0");
    const intDigits = digits.slice(0, digits.length - rounded.p);
    const fracDigits = rounded.p > 0 ? digits.slice(digits.length - rounded.p) : "";
    const intPart = style.digitGroups === null ? intDigits : groupDigits(intDigits, style.digitGroups);
    const fracPart = fracDigits === "" ? "" : style.decimalPoint + fracDigits;
    return (negative ? "-" : "") + intPart + fracPart;
}
