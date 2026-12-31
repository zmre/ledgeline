// An inline edit is written to a transaction's index, and an index is only a
// position: when an entry is added earlier in the journal, the next refresh puts
// another transaction at it, under the same row. What was being typed belongs to
// the old one.

import type {Transaction} from "#lib/domain/types.js";

/** What the page says when the transaction under an edit or an armed delete is no longer the one it began on. */
export const ENTRY_MOVED = "The journal changed, so nothing was written. Try again on the row you meant.";

/** Whether two transactions read the same, whatever refresh each came from. */
export function sameEntry(a: Transaction, b: Transaction): boolean {
    return a === b || textOf(a) === textOf(b);
}

/** The same, whatever mark (`*`, `!` or none) each has: another place may have changed it, and it is the same entry still. */
export const sameButMark = (a: Transaction, b: Transaction): boolean => sameEntry({...a, status: b.status}, b);

/** The whole transaction as text; its quantities are bigints, which JSON alone refuses. */
function textOf(txn: Transaction): string {
    return JSON.stringify(txn, (_key, value: unknown) => (typeof value === "bigint" ? value.toString() : value));
}
