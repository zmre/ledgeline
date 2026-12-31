// Insights dashboard data store: fetches /api/insights for the current
// comparison window and decodes it into the InsightsReport domain type. The
// stale-response and payload-tagging behaviour is `createResource`'s — see
// resource.svelte.ts for why both matter.

import {withFilter} from "#lib/api/filterDecode.js";
import {LedgelineApi, type ReportFilterQuery} from "#lib/api/native.js";
import {decodeInsightsReport} from "#lib/api/nativeDecode.js";
import type {CommodityQuery} from "#lib/components/commodityChoice.js";
import type {Filtered} from "#lib/filters/types.js";
import type {InsightsReport} from "#lib/reports/insightsTypes.js";
import {commodityApiParams} from "./reports.svelte";
import {createResource} from "./resource.svelte";

/** The exact query the /api/insights endpoint honors, with the tab's Commodities choice. */
export interface InsightsQueryParams extends CommodityQuery, ReportFilterQuery {
    start: string;
    end: string;
    /** Comma-separated cost-of-living exclusion prefixes; omit for the server default. */
    exclude?: string;
}

export const insights = createResource<InsightsQueryParams, Filtered<InsightsReport>>(async (serverUrl, query) => {
    const raw = await new LedgelineApi(serverUrl).insights({
        start: query.start,
        end: query.end,
        exclude: query.exclude,
        q: query.q,
        ...commodityApiParams(query),
    });
    return withFilter(raw, decodeInsightsReport(raw));
});
