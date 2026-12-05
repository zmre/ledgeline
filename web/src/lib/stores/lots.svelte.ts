// Lot tracking's app-wide state (plan 55 WP6): the status of the open book
// (does it use lots, which commodities a `lots:` tag tracks, how the
// configured hledger reads them), the holdings per-lot report, and the
// "track lots" action. Stale responses and payload tagging are
// `createResource`'s — see resource.svelte.ts.
//
// The status is read once per journal generation (the layout asks): a
// `lots:` tag or a lot annotation can appear with any edit.

import {LedgelineApi} from "#lib/api/native.js";
import {decodeHoldingsLots, decodeLotsStatus} from "#lib/api/lotsDecode.js";
import type {HoldingsLots, LotsStatus} from "#lib/holdings/lots.js";
import {createResource} from "./resource.svelte";

/** `/api/lots/status`, keyed by the journal generation it describes. */
export interface LotsStatusQuery {
    generation: string;
}

export const lotsStatus = createResource<LotsStatusQuery, LotsStatus>(async (serverUrl) => decodeLotsStatus(await new LedgelineApi(serverUrl).lotsStatus()));

/** The holdings lots view's query: the Stocks scope, as `/api/holdings` takes it. */
export interface HoldingsLotsQuery {
    asOf: string;
    accounts: string;
    mode: string;
    changes: number;
}

export const holdingsLots = createResource<HoldingsLotsQuery, HoldingsLots>(async (serverUrl, query) =>
    decodeHoldingsLots(await new LedgelineApi(serverUrl).holdingsLots({asOf: query.asOf, accounts: query.accounts, mode: query.mode}))
);

/**
 * Track `commodity`'s lots by `method`, or stop (`null`): writes the `lots:`
 * tag on its `commodity` directive. Resolves to the method now in force; the
 * journal's change notice refreshes everything that reads it.
 */
export async function trackLots(serverUrl: string, commodity: string, method: string | null): Promise<string | null> {
    const raw = (await new LedgelineApi(serverUrl).trackLots(commodity, method)) as {method?: unknown};
    return typeof raw.method === "string" ? raw.method : null;
}
