// The holdings filter's pure rules: what a click does to the
// selection, and when two scopes are the same request. No Svelte runtime —
// node-testable, like the codec beside it.

import {sameChoice} from "#lib/components/commodityChoice.js";
import type {HoldingsScope} from "#lib/holdings/types.js";

/** Whether two sets hold exactly the same members. */
export function sameMembers(a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
    if (a.size !== b.size) return false;
    for (const key of a) if (!b.has(key)) return false;
    return true;
}

/**
 * The selection after a click that names `keys` (a table row, a holding wedge,
 * a category wedge's every holding). It becomes exactly `keys`, unless it
 * already WAS exactly `keys`, in which case it clears: the same click undoes
 * itself, which is what makes click-to-filter safe to reach for.
 */
export function toggledSelection(current: ReadonlySet<string>, keys: readonly string[]): ReadonlySet<string> {
    const next = new Set(keys);
    return sameMembers(current, next) ? new Set<string>() : next;
}

/** Whether two scopes ask the engine the same question — every field, sets by membership. */
export function sameScope(a: HoldingsScope, b: HoldingsScope): boolean {
    return (
        a.asOf === b.asOf &&
        a.mode === b.mode &&
        a.gainPeriod === b.gainPeriod &&
        a.q === b.q &&
        sameMembers(a.accounts, b.accounts) &&
        sameMembers(a.holdings, b.holdings) &&
        sameChoice(a.commodities, b.commodities)
    );
}

/** One row of the Holdings dropdown: what is stored in the filter, and what the reader sees. */
export interface HoldingOption {
    key: string;
    label: string;
    /** A second, muted line: the symbol's full name, or the account path. */
    detail: string | null;
}

/**
 * The dropdown's options — the current tab's report rows — filtered by a
 * free-text search over key, label and detail (case-insensitive), so a stock
 * is found by its name as well as its symbol. Selected keys the
 * report no longer lists (a URL from another scope) are kept, at the end, so
 * the dropdown always "lists exactly what is selected" and each can still
 * be unticked.
 */
export function holdingOptions(rows: readonly HoldingOption[], selected: ReadonlySet<string>, search: string): HoldingOption[] {
    const known = new Set(rows.map((row) => row.key));
    const orphans: HoldingOption[] = [...selected]
        .filter((key) => !known.has(key))
        .sort()
        .map((key) => ({key, label: key, detail: null}));
    const needle = search.trim().toLowerCase();
    const all = [...rows, ...orphans];
    if (needle === "") return all;
    return all.filter((row) => [row.key, row.label, row.detail ?? ""].some((text) => text.toLowerCase().includes(needle)));
}

/**
 * Whether a report's filter has left none of what is `selected`. The chart and
 * the tiles would then be of nothing, below a table that has rows. With some of
 * it left, they are of that.
 */
export function noneLeft(selected: ReadonlySet<string>, rows: readonly string[]): boolean {
    return selected.size > 0 && !rows.some((key) => selected.has(key));
}

/** The holdings filter as the wire takes it: comma-joined, sorted (equal filters, equal URLs), undefined when empty (every row). */
export function filterParam(holdings: ReadonlySet<string>): string | undefined {
    return holdings.size === 0 ? undefined : [...holdings].sort().join(",");
}
