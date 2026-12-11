// The payment-matching settings the invoicer shares with Ledgeline:
// their names in the shared prefs, ranges or choices, and defaults
// (Ledgeline's, `ui_prefs/ledgeline.rs` and `RECEIVABLE_MATCHING` in
// `ui_prefs.rs`).
//
// Two are day counts (`settlementLookbackDays`, `settlementLeadDays`); one is
// a choice (`receivableMatching`): how a payment without a `match:` link is
// matched to invoices.
//
// Ledgeline's other one, `settlementToleranceBps`, isn't here: the invoicer's
// matcher (Ledgeline's `apply::candidates`) offers a short deposit as a part
// payment whatever the tolerance, so the setting would do nothing in this
// app. It is never shown or saved here, and ignored when the prefs carry it.

/** The day-count matching keys, as `ui-prefs.toml` spells them. */
export const MATCHING_DAY_KEYS = ["settlementLookbackDays", "settlementLeadDays"] as const;
export type MatchingDayKey = (typeof MATCHING_DAY_KEYS)[number];

/**
 * How a payment without a `match:` link is matched to invoices:
 * `invoice-tag` follows a link, else the `invoice:` number it names, else the
 * customer's oldest open invoice; `links` settles by links alone; `fifo`
 * always pays the oldest open invoice.
 */
export const RECEIVABLE_MATCHINGS = ["links", "invoice-tag", "fifo"] as const;
export type ReceivableMatching = (typeof RECEIVABLE_MATCHINGS)[number];
export const RECEIVABLE_MATCHING_DEFAULT: ReceivableMatching = "invoice-tag";

/** Every matching key, in the order the Settings page shows them. */
export const MATCHING_KEYS = ["receivableMatching", ...MATCHING_DAY_KEYS] as const;
export type MatchingKey = (typeof MATCHING_KEYS)[number];

export type Matching = Record<MatchingDayKey, number> & {receivableMatching: ReceivableMatching};

/** Each day-count key's range and default (Ledgeline's, `ui_prefs/ledgeline.rs`). */
export const MATCHING_SPEC: Readonly<Record<MatchingDayKey, {min: number; max: number; fallback: number}>> = {
    settlementLookbackDays: {min: 0, max: 3650, fallback: 180},
    settlementLeadDays: {min: 0, max: 60, fallback: 4},
};

export const defaultMatching = (): Matching => ({
    receivableMatching: RECEIVABLE_MATCHING_DEFAULT,
    settlementLookbackDays: MATCHING_SPEC.settlementLookbackDays.fallback,
    settlementLeadDays: MATCHING_SPEC.settlementLeadDays.fallback,
});

export const isMatchingDayKey = (key: string): key is MatchingDayKey => (MATCHING_DAY_KEYS as readonly string[]).includes(key);

/** `value` as a whole number inside `key`'s range; not a number: the default. */
export function clampMatching(key: MatchingDayKey, value: unknown): number {
    const {min, max, fallback} = MATCHING_SPEC[key];
    if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
    return Math.min(max, Math.max(min, Math.round(value)));
}

/** `value` as `key` holds it: a day count clamped, a choice from its list; otherwise the default. */
export function cleanMatching<K extends MatchingKey>(key: K, value: unknown): Matching[K] {
    if (isMatchingDayKey(key)) return clampMatching(key, value) as Matching[K];
    return (RECEIVABLE_MATCHINGS.includes(value as ReceivableMatching) ? value : RECEIVABLE_MATCHING_DEFAULT) as Matching[K];
}

/** `key`'s default. */
export const matchingFallback = <K extends MatchingKey>(key: K): Matching[K] => defaultMatching()[key];
