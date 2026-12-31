// Home's own journal summary, for a Commodities choice other than as recorded.
//
// As recorded, Home reads the journal view's summary (`journalView.summary`),
// the one the footer and the toolbar badges read, and asks for nothing more.
// Under a choice it asks `/api/journal/summary` again with the choice, so the
// journal's footer, rows and badges stay as recorded while Home's big numbers
// and charts are converted. Stale responses are `createResource`'s to drop.

import {LedgelineApi, type JournalQueryFilter} from "#lib/api/native.js";
import {decodeJournalSummary} from "#lib/api/journalViewDecode.js";
import type {CommodityQuery} from "#lib/components/commodityChoice.js";
import type {JournalSummary} from "#lib/journalView/types.js";
import {commodityApiParams} from "./reports.svelte";
import {createResource} from "./resource.svelte";

export interface HomeSummaryQuery {
    /** The journal generation the answer must describe. */
    generation: string;
    /** The journal view's filter. */
    filter: JournalQueryFilter;
    /** Home's Commodities choice. */
    commodity: CommodityQuery;
}

export const homeSummary = createResource<HomeSummaryQuery, JournalSummary>(async (serverUrl, query) =>
    decodeJournalSummary(await new LedgelineApi(serverUrl).journalSummary(query.filter, undefined, null, commodityApiParams(query.commodity)))
);

/**
 * One key per question, so a held answer is only read for the question it
 * answers. The account set is spelled out: JSON writes a `Set` as `{}`.
 */
export function homeSummaryKey(query: HomeSummaryQuery): string {
    const {from, to, accounts, query: text, within} = query.filter;
    return JSON.stringify([query.generation, from, to, [...accounts].sort(), text, within ?? null, query.commodity]);
}
