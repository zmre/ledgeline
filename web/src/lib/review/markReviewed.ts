// Mark one transaction reviewed straight from the journal list (the
// narrow card's swipe right and its long-press menu), without opening the
// review card.
//
// The same `reviewed:<date>` tag the card's "Reviewed" box writes,
// through the same batch route. Journal rows carry no fingerprint, so
// `fingerprintOf` asks for it first, inside the one write.

import {REVIEWED_TAG} from "#lib/api/editMapping.js";
import type {LedgelineApi, WireEditOp} from "#lib/api/native.js";
import {decodeBatchResult} from "#lib/api/reviewDecode.js";
import type {ISODate, Transaction} from "#lib/domain/types.js";
import {fingerprintOf} from "#lib/reconcile/guard.svelte.js";
import type {BatchResult} from "#lib/review/types.js";
import {editing, type WriteResult} from "#lib/stores/editing.svelte.js";

/** The one op that marks a transaction reviewed on `today`. */
export function reviewedOps(today: ISODate): WireEditOp[] {
    return [{op: "setTxnTag", name: REVIEWED_TAG, value: today}];
}

/** The write itself, given an API: fetch the fingerprint, then tag. */
export async function markReviewedWith(api: LedgelineApi, txn: Transaction, today: ISODate): Promise<BatchResult> {
    const fingerprint = await fingerprintOf(api, txn);
    return decodeBatchResult(await api.batchTransactions({edits: [{index: txn.index, fingerprint, ops: reviewedOps(today)}]}));
}

/** Mark `txn` reviewed on `today`; the journal is re-read on success. */
export function markReviewed(txn: Transaction, today: ISODate): Promise<WriteResult<BatchResult>> {
    return editing.write((api) => markReviewedWith(api, txn, today));
}
