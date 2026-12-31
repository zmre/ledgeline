// Reports data store: fetches the native /api/reports/{tab} endpoint for the
// active ReportParams and decodes it into the existing SectionedReport/
// PeriodReport domain types, so the existing UI renders unchanged. A monotonic
// request token drops stale responses when params change faster than the
// network answers; the last good report stays visible across a refetch (only
// the very first load shows a spinner).

import {withFilter} from "#lib/api/filterDecode.js";
import {LedgelineApi, type ChosenParams, type CommodityParams, type ReportFilterQuery} from "#lib/api/native.js";
import {commodityQuery, parseList, type ChosenQuery, type CommodityChoice, type CommodityQuery} from "#lib/components/commodityChoice.js";
import {
    decodeAccountReport,
    decodeBalanceSheetColumns,
    decodeBalanceSheetReport,
    decodeCashFlowStatement,
    decodeIncomeStatementReport,
    decodePeriodReport,
} from "#lib/api/nativeDecode.js";
import type {Filtered} from "#lib/filters/types.js";
import type {
    AccountReport,
    BalanceSheetColumns,
    BalanceSheetReport,
    CashFlowStatement,
    IncomeStatementReport,
    PeriodReport,
    SectionedReport,
} from "#lib/reports/types.js";
import {isPeriodInterval, type PeriodInterval, type ReportInterval, type ReportParams} from "#lib/reports/ui/params.js";
import type {LoadStatus} from "./loadState";
import {createResource} from "./resource.svelte";

/**
 * The union of every report shape the store can hold.
 *
 * `SectionedReport` is still in it although no tab fetches one any more (bs and
 * is both moved to their grouped shapes): it is the type the hledger parity
 * goldens decode into, and removing it from the union would make the page's
 * `"kind" in current` narrowing vacuous rather than meaningful.
 */
export type AnyReport = SectionedReport | PeriodReport | BalanceSheetReport | BalanceSheetColumns | IncomeStatementReport | CashFlowStatement | AccountReport;

/**
 * The exact query for one tab — only the fields that endpoint honors, so the fetch effect refires minimally.
 *
 * The balance sheet, P&L and Accounts carry their tab's Commodities choice as
 * flat `CommodityQuery` fields, so `sameReportQuery` still compares primitives.
 */
export type ReportQuery = TabQuery & ReportFilterQuery;

type TabQuery =
    // Insights, Subscriptions and Custom are served by their own stores
    // (insights.svelte.ts / subscriptions.svelte.ts / customReport.svelte.ts);
    // these inert variants only keep the tab switches exhaustive — none is
    // ever fetched here.
    | {tab: "insights"}
    | {tab: "subs"}
    | {tab: "custom"}
    | ({tab: "bs"; asOf: string} & CommodityQuery)
    // The multi-period sheet: one column per period end from `from`, the last
    // at `asOf`. A separate variant, not optional keys, so a single-date query
    // never changes identity when the (inert) start moves.
    | ({tab: "bs"; asOf: string; from: string; interval: PeriodInterval} & CommodityQuery)
    // `depth` null = unlimited, which the endpoint spells by omitting it;
    // a number clips each group's outline rows.
    // `budget`: the Budget column, so toggling it refetches.
    | ({tab: "is"; from: string; to: string; interval: ReportInterval; depth: number | null; budget: boolean} & CommodityQuery)
    // From/To, not End + Periods: only the range and its grain.
    | ({tab: "cf"; from: string; to: string; interval: ReportInterval; depth: number} & CommodityQuery)
    // Net worth always values: its `value` is never "none" (see `netWorthQuery`).
    | ({tab: "nw"; end: string; interval: ReportInterval; count: number; depth: number} & ChosenQuery)
    // Cash flow's window, plus whether empty accounts are rows.
    | ({tab: "accounts"; from: string; to: string; interval: ReportInterval; depth: number; empty: boolean} & CommodityQuery);

/** Map ReportParams → the active tab's endpoint query (drives both the fetch and the refetch key). */
export function buildReportQuery(params: ReportParams): TabQuery {
    switch (params.tab) {
        case "insights":
            return {tab: "insights"};
        case "subs":
            return {tab: "subs"};
        case "custom":
            return {tab: "custom"};
        case "bs": {
            const choice = commodityQuery(params.commodities.bs);
            return isPeriodInterval(params.interval)
                ? {tab: "bs", asOf: params.asOf, from: params.bsFrom, interval: params.interval, ...choice}
                : {tab: "bs", asOf: params.asOf, ...choice};
        }
        case "is":
            return {
                tab: "is",
                from: params.from,
                to: params.to,
                interval: params.interval,
                depth: params.isDepth,
                budget: params.isBudget,
                ...commodityQuery(params.commodities.is),
            };
        case "cf":
            return {
                tab: "cf",
                from: params.cfFrom,
                to: params.cfTo,
                interval: params.interval,
                depth: params.depth,
                ...commodityQuery(params.commodities.cf),
            };
        case "nw":
            return {tab: "nw", end: params.end, interval: params.interval, count: params.count, depth: params.depth, ...netWorthQuery(params.commodities.nw)};
        case "accounts":
            return {
                tab: "accounts",
                from: params.cfFrom,
                to: params.cfTo,
                interval: params.interval,
                depth: params.depth,
                empty: params.empty,
                ...commodityQuery(params.commodities.accounts),
            };
    }
}

/**
 * Net worth's query for `choice`. Its `showIn: null` is market value, the
 * endpoint's default, so nothing says "as recorded": `value` stays unset.
 */
export function netWorthQuery(choice: CommodityChoice): ChosenQuery {
    return {...commodityQuery(choice), value: null};
}

/** A `CommodityQuery`'s fields as the API client takes them: `value=none` or `valueIn`, `atCost`, and the two lists. */
export function commodityApiParams(query: ChosenQuery): ChosenParams;
export function commodityApiParams(query: CommodityQuery): CommodityParams;
export function commodityApiParams(query: CommodityQuery): CommodityParams {
    return {
        value: query.value ?? undefined,
        valueIn: query.valueIn ?? undefined,
        atCost: query.atCost,
        only: query.only === null ? undefined : parseList(query.only),
        except: query.except === null ? undefined : parseList(query.except),
    };
}

/**
 * Whether two queries ask for exactly the same report.
 *
 * Used to gate the export: `exportInfo` names and titles the workbook from the
 * CURRENT controls while the workbook itself is built from the report the store
 * is holding, so those two may only ever be combined when they are the same
 * request (FE-1). Both are flat records of primitives.
 */
export function sameReportQuery(a: ReportQuery, b: ReportQuery): boolean {
    const left: Record<string, unknown> = {...a};
    const right: Record<string, unknown> = {...b};
    const keys = Object.keys(left);
    if (keys.length !== Object.keys(right).length) return false;
    return keys.every((key) => left[key] === right[key]);
}

async function fetchReport(api: LedgelineApi, query: ReportQuery): Promise<Filtered<AnyReport>> {
    const {q} = query;
    switch (query.tab) {
        case "insights":
        case "subs":
        case "custom":
            // Unreachable: the reports page loads these from their own stores and
            // never calls this one for those tabs.
            throw new Error(`${query.tab} is served by its own store`);
        case "bs":
            // The GROUPED endpoint: three boxes, as recorded unless the
            // Commodities choice converts. `/api/reports/balancesheet` still
            // exists and is still golden-tested — it is just no longer what the
            // tab renders.
            //
            // No `depth`: absent means UNCLAMPED on this endpoint, which is what
            // expanding a group has to show. It cannot be spelled as a number —
            // `depth=0` is already hledger's totals-only.
            //
            // Multi-period: the same sheet at each period end, pivoted by the
            // engine into one tree with a figure per column.
            if ("interval" in query) {
                return api
                    .balanceSheetColumns({from: query.from, to: query.asOf, interval: query.interval, q, ...commodityApiParams(query)})
                    .then((raw) => withFilter(raw, decodeBalanceSheetColumns(raw)));
            }
            return api.balanceSheetGrouped({asOf: query.asOf, q, ...commodityApiParams(query)}).then((raw) => withFilter(raw, decodeBalanceSheetReport(raw)));
        case "is":
            // The GROUPED endpoint: ladder-ordered boxes beside the prior
            // period's, as recorded unless the Commodities choice converts.
            // `/api/reports/incomestatement` still exists and is still
            // golden-tested — it is just no longer what the tab renders.
            //
            // No `compare` control: on Total the engine's default (the previous
            // equal-length window) is what the comparison column shows. Any other interval is one column per bucket with NO
            // comparison, which the engine requires be said out loud.
            return api
                .incomeStatementGrouped({
                    from: query.from,
                    to: query.to,
                    interval: query.interval,
                    compare: query.interval === "total" ? undefined : "none",
                    depth: query.depth ?? undefined,
                    budget: query.budget,
                    q,
                    ...commodityApiParams(query),
                })
                .then((raw) => withFilter(raw, decodeIncomeStatementReport(raw)));
        case "cf":
            // The statement of cash flows: net income, adjusted by every
            // non-cash balance-sheet change, reconciled to cash.
            return api
                .cashFlow({from: query.from, to: query.to, interval: query.interval, depth: query.depth, q, ...commodityApiParams(query)})
                .then((raw) => withFilter(raw, decodeCashFlowStatement(raw)));
        case "nw": {
            // No `value`: net worth's default is market value, and it refuses "none".
            const {valueIn, atCost, only, except} = commodityApiParams(query);
            return api
                .netWorth({end: query.end, interval: query.interval, count: query.count, depth: query.depth, q, valueIn, atCost, only, except})
                .then((raw) => withFilter(raw, decodePeriodReport(raw)));
        }
        case "accounts":
            return api
                .accounts({
                    from: query.from,
                    to: query.to,
                    interval: query.interval,
                    depth: query.depth,
                    empty: query.empty,
                    q,
                    ...commodityApiParams(query),
                })
                .then((raw) => withFilter(raw, decodeAccountReport(raw)));
    }
}

/**
 * The report store: the held report AND the query that produced it, kept as one
 * value by `createResource` so they can never drift apart.
 *
 * `cf`/`nw` are both `PeriodReport`, and `bs`/`is` were both `SectionedReport`
 * when this was written, so the report's own shape cannot say which tab it
 * belongs to and no type error is possible when they are mixed up. The page used
 * to pick a renderer by shape alone: a balance sheet that was already loaded
 * stayed on screen — and in the export — when the P&L tab's fetch failed, under
 * the P&L's label (FE-1). Tagging the payload with its query is what lets the
 * page refuse, and `reports.query` is how it asks.
 *
 * `bs` and `is` now carry distinct `kind` tags, which settles the RENDERER
 * choice but says nothing about which tab a report answers: two P&Ls over
 * different ranges share a `kind` and still must not be shown for one another.
 * The query tag is what covers that, and it is still the only thing that does.
 *
 * `report` is the historical name for the payload; the underlying resource
 * calls it `value`.
 */
const resource = createResource<ReportQuery, Filtered<AnyReport>>((serverUrl, query) => fetchReport(new LedgelineApi(serverUrl), query));

export const reports = {
    /** The last successfully decoded report, or null before the first load. */
    get report(): Filtered<AnyReport> | null {
        return resource.value;
    },
    /** The query `report` came from — compare against the live one before rendering or exporting it. */
    get query(): ReportQuery | null {
        return resource.query;
    },
    get status(): LoadStatus {
        return resource.status;
    },
    get error(): Error | null {
        return resource.error;
    },
    /** A newer query is being answered while `report` is still the last one's. */
    get refreshing(): boolean {
        return resource.refreshing;
    },
    /** Fetch + decode the report for `query`; stale responses (superseded by a newer load) are discarded. */
    load: resource.load,
};
