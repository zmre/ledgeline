// Subscriptions data store: fetches /api/subscriptions and decodes it into the
// SubscriptionsReport domain type. The stale-response and payload-tagging
// behaviour is `createResource`'s — see resource.svelte.ts.
//
// Unlike the report/insights stores this takes no period: detection always
// scans a trailing window ending at `asOf`, which the caller supplies from the
// browser's local clock so the window is deterministic and in the user's own
// timezone (rather than the server's UTC today).

import {withFilter} from "#lib/api/filterDecode.js";
import {LedgelineApi, type ReportFilterQuery} from "#lib/api/native.js";
import {decodeSubscriptionsReport} from "#lib/api/nativeDecode.js";
import type {CommodityQuery} from "#lib/components/commodityChoice.js";
import type {Filtered} from "#lib/filters/types.js";
import type {SubscriptionsReport} from "#lib/reports/insightsTypes.js";
import {commodityApiParams} from "./reports.svelte";
import {createResource} from "./resource.svelte";

/** The trailing window's end date, and the tab's Commodities choice. */
export interface SubscriptionsQuery extends CommodityQuery, ReportFilterQuery {
    readonly asOf: string;
}

/** `load(serverUrl, query)`. */
export const subscriptions = createResource<SubscriptionsQuery, Filtered<SubscriptionsReport>>(async (serverUrl, query) => {
    const raw = await new LedgelineApi(serverUrl).subscriptions({asOf: query.asOf, q: query.q, ...commodityApiParams(query)});
    return withFilter(raw, decodeSubscriptionsReport(raw));
});
