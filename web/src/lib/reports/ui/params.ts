// Report tab/controls ⇄ URL-query codec. Pure module (no Svelte/DOM
// imports) so the round-trip is unit-testable under node; the reports page owns
// the replaceState glue (same pattern as filters/urlSync.ts).
//
// Scheme: `?tab=bs|is|cf|nw` plus the ACTIVE tab's controls, written in full
// (`asof`/`from`+`to`/`end`, `interval`, `count`, `depth`) so a shared or
// reloaded URL reproduces the exact report even when the defaults (today-based)
// have moved on. Params for inactive tabs are never written.
//
// Two older URL shapes are still read: a P&L link with no
// `interval` predates that control and means Total, and a cash-flow link with
// `end`/`count` but no `from` is translated to the from/to range it showed.
// A balance-sheet link with no `interval` is the single-date sheet it always
// was; its multi-period mode adds `interval` and `from`.
//
// The balance sheet, P&L and Accounts each carry their own Commodities choice
// as `in`, `cost`, `only`/`except` (see `commodityChoiceToSearch`), and As
// recorded as `show=recorded`; a link that says nothing leaves it to what is
// remembered, else to the main money. An older
// Accounts link's `commodity=X&as=Y` reads as `only=X&in=Y`.

import {
    AS_RECORDED,
    AS_RECORDED_LABEL,
    choiceLabel,
    cleanCommodityChoice,
    isAsRecorded,
    isOnly,
    listKey,
    MARKET_VALUE_LABEL,
    offersChoice,
    followRemembered,
    parseList,
    type CommodityChoice,
} from "#lib/components/commodityChoice.js";
import type {ISODate} from "#lib/domain/types.js";
import type {ReportCommodities} from "#lib/reports/types.js";
import type {DepthCommand, DepthSpec} from "#lib/settings/hledgerConfTypes.js";
import {bucketEnd, bucketStart, lastNBuckets, today} from "#lib/reports/periods.js";
import {clampedInt, isIsoDate} from "#lib/url/params.js";

export type ReportTab = "insights" | "bs" | "is" | "cf" | "nw" | "accounts" | "subs" | "custom";
/** A bucketing grain: one column per month, quarter or year. */
export type PeriodInterval = "monthly" | "quarterly" | "yearly";

/**
 * A report's column grain. `total` is ONE column over the whole range — the
 * P&L's comparative statement, or cash flow's single column — and is offered
 * only by the ranged reports (see `TAB_CONTROLS.*.intervals`). `daily` and
 * `weekly` are offered only by the Accounts tab.
 */
export type ReportInterval = "total" | "daily" | "weekly" | PeriodInterval;

export const INTERVAL_LABELS: Record<ReportInterval, string> = {
    total: "Total",
    daily: "Daily",
    weekly: "Weekly",
    monthly: "Monthly",
    quarterly: "Quarterly",
    yearly: "Yearly",
};

/**
 * The Interval option's label on `tab`. The balance sheet's one-column grain
 * is the sheet as of a single date, and nothing is totalled on it, so it says
 * so rather than "Total". Every other tab reads `INTERVAL_LABELS`.
 */
export function intervalLabel(tab: ReportTab, interval: ReportInterval): string {
    return tab === "bs" && interval === "total" ? "Single date" : INTERVAL_LABELS[interval];
}

/** Whether `interval` is a month, quarter or year: the grains every periodic report takes (the balance sheet's columns, net worth). */
export function isPeriodInterval(interval: ReportInterval): interval is PeriodInterval {
    return interval === "monthly" || interval === "quarterly" || interval === "yearly";
}

/** Whether the balance sheet is in its multi-period mode (one column per period end). */
export function bsMultiPeriod(p: Pick<ReportParams, "interval">): boolean {
    return p.interval !== "total";
}

/** Every grain, in the order the Interval select lists them. */
const ALL_INTERVALS: readonly ReportInterval[] = ["total", "monthly", "quarterly", "yearly"];
/**
 * The Accounts tab's grains: every one, down to a day. Daily and weekly suit
 * journals that count things (commits, reps, km), and the server caps a
 * report at 1200 columns, so a long range is still answered with an error
 * rather than a frozen page. The statements stay at a month or coarser.
 */
const ACCOUNT_INTERVALS: readonly ReportInterval[] = ["total", "daily", "weekly", "monthly", "quarterly", "yearly"];
/**
 * The grains a snapshot report can take. Net worth's columns are balances AT a
 * date, and summing them into a Total means nothing, so it is never offered.
 */
const PERIODIC_INTERVALS: readonly ReportInterval[] = ["monthly", "quarterly", "yearly"];

// Insights is the first (default) tab — the dashboard shown when Reports opens.
export const TAB_ORDER: ReportTab[] = ["insights", "bs", "is", "cf", "nw", "accounts", "subs", "custom"];

/**
 * The tabs with a Commodities control, each with a choice of its own.
 * ReportControls shows it on the statements; Insights and Subscriptions
 * carry their own, inside their panels.
 */
export type CommodityTab = "bs" | "is" | "cf" | "nw" | "accounts" | "insights" | "subs";
export const COMMODITY_TABS: readonly CommodityTab[] = ["bs", "is", "cf", "nw", "accounts", "insights", "subs"];

/** Whether `tab` has a Commodities control. */
export function hasCommodityChoice(tab: ReportTab): tab is CommodityTab {
    return (COMMODITY_TABS as readonly string[]).includes(tab);
}

/**
 * What `showIn: null` reads as on `tab`: "Market value" on Net worth, which
 * always values (each holding at its latest price, as hledger's `-V`, or else
 * at what it cost), and "As recorded" everywhere else.
 */
export function unconvertedLabel(tab: CommodityTab): string {
    return tab === "nw" ? MARKET_VALUE_LABEL : AS_RECORDED_LABEL;
}

/**
 * Every view with a remembered Commodities choice: the Reports tabs, then
 * Budget, Projections, Holdings and the Home charts. A Reports tab offers the
 * control once it is in `COMMODITY_TABS`.
 */
export type CommodityView = CommodityTab | "nw" | "cf" | "insights" | "subs" | "budget" | "projections" | "holdings" | "home";
export const COMMODITY_VIEWS: readonly CommodityView[] = ["bs", "is", "accounts", "nw", "cf", "insights", "subs", "budget", "projections", "holdings", "home"];

/**
 * The views that open in the money the books mostly use while the user has
 * chosen nothing: the statements and Insights, where as recorded lists every
 * stock on its own line. The others keep the reading they are built on. Net
 * Worth and Holdings always value, and would drop money no rate reaches; Home
 * leads with the main money already; Budget compares each goal with spending
 * in the goal's own commodity; Projections value everything but the P&L; and a
 * subscription is what it bills, which converting at each day's rate can hide.
 */
export const MAIN_MONEY_VIEWS = ["bs", "is", "cf", "accounts", "insights"] as const satisfies readonly CommodityTab[];
export type MainMoneyView = (typeof MAIN_MONEY_VIEWS)[number];

/** Whether `view` opens in the main money ({@link MAIN_MONEY_VIEWS}). */
export function opensInMainMoney(view: ReportTab | CommodityView): view is MainMoneyView {
    return (MAIN_MONEY_VIEWS as readonly string[]).includes(view);
}

/**
 * Every view's Commodities choice. Null on a view that opens in the main money
 * is nothing chosen, which is not the same as choosing As recorded.
 */
export type CommodityChoices = Readonly<Record<MainMoneyView, CommodityChoice | null> & Record<Exclude<CommodityView, MainMoneyView>, CommodityChoice>>;

/** Every view's choice before anything is remembered. */
export function unchosenChoices(): CommodityChoices {
    return Object.fromEntries(COMMODITY_VIEWS.map((view) => [view, opensInMainMoney(view) ? null : AS_RECORDED])) as unknown as CommodityChoices;
}

export const TAB_LABELS: Record<ReportTab, string> = {
    insights: "Insights",
    bs: "Balance Sheet",
    is: "P&L",
    cf: "Cash Flow",
    nw: "Net Worth",
    accounts: "Accounts",
    subs: "Subscriptions",
    custom: "Custom",
};

/** One flat parameter set shared by all tabs, so switching tabs keeps settings. */
export interface ReportParams {
    tab: ReportTab;
    /** Balance sheet: point-in-time date (INCLUSIVE, engine semantics); the last column's end in multi-period mode. */
    asOf: ISODate;
    /**
     * Balance sheet, multi-period mode only: the first period's start (INCLUSIVE).
     * Its own field, like `cfFrom`, so the sheet's default (the trailing twelve
     * months) and its last-used start survive a tab switch. Written to the URL as
     * `from`, and only while the Interval is not Total.
     */
    bsFrom: ISODate;
    /** Income statement range (both INCLUSIVE). */
    from: ISODate;
    to: ISODate;
    /**
     * Cash flow range (both INCLUSIVE). Its own pair rather than the P&L's, so
     * each tab keeps its own default (a calendar year vs the trailing twelve
     * months) and its own last-used range across a tab switch. Written to the
     * URL as `from`/`to`, like the P&L's — only the active tab's are written.
     */
    cfFrom: ISODate;
    cfTo: ISODate;
    /** Net worth: date whose bucket is the last column (INCLUSIVE). */
    end: ISODate;
    interval: ReportInterval;
    /** Net worth lookback bucket count. */
    count: number;
    /** Account depth clamp. */
    depth: number;
    /**
     * The P&L's own depth: null = unlimited, its default. Its own
     * field rather than `depth` because that one defaults to 3 and is shared
     * by the period reports, while a P&L opens on every account.
     */
    isDepth: number | null;
    /** The P&L's Budget column: on writes `budget=1`, off writes nothing. */
    isBudget: boolean;
    /** Accounts: whether declared and known accounts with nothing in any column are rows too. */
    empty: boolean;
    /**
     * The balance sheet's, P&L's and Accounts' Commodities choices, one per
     * tab: which commodities each keeps and what it shows them in. Part of the
     * report query (the engine filters and converts). Only the active tab's is
     * written to the URL.
     */
    commodities: CommodityChoices;
    /** Insights: inclusive comparison-span start (split at its midpoint by the engine). */
    insStart: ISODate;
    /** Insights: inclusive comparison-span end. */
    insEnd: ISODate;
}

/** Which controls each tab shows (drives ReportControls) and which params it serializes. */
export interface ControlsConfig {
    asOf: boolean;
    /**
     * A From date before As of, shown only while the Interval is not Total: the
     * balance sheet's multi-period mode, whose columns end at each period's end
     * and the last at As of. Total (labelled "Single date") is the one-column sheet.
     */
    asOfFrom: boolean;
    range: boolean;
    end: boolean;
    /** The Interval select's options, in order; empty = no Interval control. */
    intervals: readonly ReportInterval[];
    count: boolean;
    depth: boolean;
    /** The P&L's Budget checkbox: an italic Budget column beside Total. */
    budget: boolean;
}

export const TAB_CONTROLS: Record<ReportTab, ControlsConfig> = {
    // Insights owns its own period control (PeriodControl), so the shared
    // ReportControls bar shows nothing for it.
    insights: {asOf: false, asOfFrom: false, range: false, end: false, intervals: [], count: false, depth: false, budget: false},
    // No depth on the balance sheet: groups ARE the reading and the accounts
    // inside one are a drill-down, so a clamp had almost nothing left to move —
    // and what it did move it moved wrongly, hiding accounts with no control on
    // screen to ask for them back. Expanding a group now shows all of it (the
    // engine is asked for an unclamped report), single-child chains still
    // compressed by `compressSectionRows`.
    //
    // The Interval defaults to Total, shown as "Single date": the sheet as of
    // one day, exactly as before. Monthly, Quarterly or Yearly turn it into one
    // column per period end from a From date, the last column at As of: the
    // P&L's range-and-grain parameterisation, anchored on As of.
    bs: {asOf: true, asOfFrom: true, range: false, end: false, intervals: ALL_INTERVALS, count: false, depth: false, budget: false},
    // The income statement's depth slider is back: its rows are a readable outline now, so lowering the depth visibly
    // folds leaves into their ancestor rows and raising it brings them back. It
    // reads `isDepth` (null = unlimited, the default), never the shared `depth`.
    // The range stays — a P&L is a report ABOUT a period, and that is the one
    // thing it cannot infer. The Interval is Total (one column, compared with
    // the prior window) or one column per bucket plus a Total.
    is: {asOf: false, asOfFrom: false, range: true, end: false, intervals: ALL_INTERVALS, count: false, depth: true, budget: true},
    // Cash flow is a report about a period too: From/To replaced
    // End + Periods, so the range is named rather than counted backwards.
    cf: {asOf: false, asOfFrom: false, range: true, end: false, intervals: ALL_INTERVALS, count: false, depth: true, budget: false},
    nw: {asOf: false, asOfFrom: false, range: false, end: true, intervals: PERIODIC_INTERVALS, count: true, depth: true, budget: false},
    // Every account per period (2026-10-28): a report about a period, like
    // cash flow, whose window it shares.
    accounts: {asOf: false, asOfFrom: false, range: true, end: false, intervals: ACCOUNT_INTERVALS, count: false, depth: true, budget: false},
    // Subscriptions scan a fixed trailing window, so they expose no controls.
    subs: {asOf: false, asOfFrom: false, range: false, end: false, intervals: [], count: false, depth: false, budget: false},
    // A block of a Reporter report: its dates and depth are the report's own.
    custom: {asOf: false, asOfFrom: false, range: false, end: false, intervals: [], count: false, depth: false, budget: false},
};

/**
 * What the controls bar is set to, in a line: the folded bar's summary below
 * `sm` (`FoldedControls`). Only what the tab's bar shows, in its order: the
 * dates, then the Interval (and Periods), then the depth, then the
 * Commodities choice when the control shows (`offered`, the report's block)
 * and it isn't how the tab opens. `""` for a tab with no controls.
 */
export function controlsSummary(p: ReportParams, offered: ReportCommodities | null = null): string {
    const config = TAB_CONTROLS[p.tab];
    const range = rangeKeys(p.tab);
    const parts: string[] = [];
    if (config.asOf) parts.push(config.asOfFrom && bsMultiPeriod(p) ? `${p.bsFrom} – ${p.asOf}` : `as of ${p.asOf}`);
    if (config.range) parts.push(`${p[range.from]} – ${p[range.to]}`);
    if (config.intervals.length > 0) {
        const interval = intervalLabel(p.tab, p.interval);
        parts.push(config.count ? `${p.count} × ${interval.toLowerCase()} to ${p.end}` : interval);
    } else if (config.end) parts.push(`to ${p.end}`);
    // The P&L names its own depth.
    if (config.depth) parts.push(p.tab === "is" ? (p.isDepth === null ? "all depths" : `depth ${p.isDepth}`) : `depth ${p.depth}`);
    if (config.budget && p.isBudget) parts.push("budget");
    if (hasCommodityChoice(p.tab) && offersChoice(offered)) {
        const choice = p.commodities[p.tab];
        const asOpened = choice === null || (!opensInMainMoney(p.tab) && isAsRecorded(choice));
        if (!asOpened) parts.push(choiceLabel(choice, offered.present, unconvertedLabel(p.tab)));
    }
    return parts.join(" · ");
}

// --- The P&L's depth -------------------------------------------

/** What the P&L's Depth slider shows: its depth, or the max for unlimited. */
export function isDepthShown(p: ReportParams, max: number): number {
    return Math.max(1, Math.min(p.isDepth ?? max, max));
}

/**
 * The P&L depth a slider value means: unlimited at the max, so a P&L slid all
 * the way up keeps showing every account even after the journal grows deeper.
 */
export function isDepthFromSlider(value: number, max: number): number | null {
    return value >= max ? null : value;
}

/**
 * The params a tab's From/To controls read and write: the P&L's `from`/`to`
 * or cash flow's own `cfFrom`/`cfTo`. One answer, used by the URL codec, the
 * controls, the query builder and the export title alike.
 */
export function rangeKeys(tab: ReportTab): {from: "from" | "cfFrom"; to: "to" | "cfTo"} {
    // Accounts shares cash flow's window: the same trailing-year default, and
    // switching between the two keeps the range on screen.
    return sharesCashFlowRange(tab) ? {from: "cfFrom", to: "cfTo"} : {from: "from", to: "to"};
}

/** Cash flow and Accounts read one range (`cfFrom`/`cfTo`). */
export function sharesCashFlowRange(tab: ReportTab): boolean {
    return tab === "cf" || tab === "accounts";
}

/** Per-tab default interval/count, applied on tab activation (the P&L opens on
 *  its Total statement, cash flow monthly, net worth yearly/5). Depth is shared. */
export const TAB_DEFAULTS: Record<ReportTab, {interval: ReportInterval; count: number}> = {
    insights: {interval: "monthly", count: 12}, // inert (insights ignores interval/count)
    bs: {interval: "total", count: 12}, // the single-date sheet; count inert (a range, not a lookback)
    is: {interval: "total", count: 12}, // count inert: the P&L has a range, not a lookback
    cf: {interval: "monthly", count: 12},
    nw: {interval: "yearly", count: 5},
    accounts: {interval: "monthly", count: 12},
    subs: {interval: "monthly", count: 12}, // inert (subscriptions ignore interval/count)
    custom: {interval: "monthly", count: 12}, // inert (the report says its own)
};

export const MAX_COUNT = 120;

// --- Insights comparison-period presets ------------------------------------
// Each preset is a whole-month span of `spanMonths` COMPLETE months ending with
// the last fully-elapsed month; the engine splits it at its midpoint into two
// equal halves (previous vs current). "Year-over-year" (24 months → two clean
// 12-month halves) is the default.

export type InsightsPreset = "yoy" | "hoh" | "qoq" | "mom";

export const INSIGHTS_PRESETS: {id: InsightsPreset; label: string; spanMonths: number}[] = [
    {id: "yoy", label: "Year over year", spanMonths: 24},
    {id: "hoh", label: "Half over half", spanMonths: 12},
    {id: "qoq", label: "Quarter over quarter", spanMonths: 6},
    {id: "mom", label: "Month over month", spanMonths: 2},
];

/** The default insights preset: trailing two years, split into two 12-month halves. */
export const DEFAULT_INSIGHTS_PRESET: InsightsPreset = "yoy";

/** Resolve a preset to an inclusive `[start, end]` span relative to `now`. */
export function insightsPresetRange(preset: InsightsPreset, now: ISODate = today()): {start: ISODate; end: ISODate} {
    const spanMonths = INSIGHTS_PRESETS.find((p) => p.id === preset)?.spanMonths ?? 24;
    // `spanMonths + 1` monthly buckets: the newest is the current (partial)
    // month, so the span runs from the oldest bucket to the last COMPLETE month.
    const monthly = lastNBuckets(now, "monthly", spanMonths + 1);
    return {start: bucketStart(monthly[0]), end: bucketEnd(monthly[monthly.length - 2])};
}

/** Which insights preset (if any) the current span matches; "custom" otherwise. */
export function activeInsightsPreset(start: ISODate, end: ISODate, now: ISODate = today()): InsightsPreset | "custom" {
    for (const {id} of INSIGHTS_PRESETS) {
        const range = insightsPresetRange(id, now);
        if (range.start === start && range.end === end) return id;
    }
    return "custom";
}

/** The P&L's default From for a range ending on `end`: January 1 of its year (year to date). */
const yearStart = (end: ISODate): ISODate => `${end.slice(0, 4)}-01-01`;

/** The first day of the month `months - 1` months before `end`'s: `months` monthly columns ending with `end`'s. */
const monthsBack =
    (months: number) =>
    (end: ISODate): ISODate =>
        bucketStart(lastNBuckets(end, "monthly", months)[0]);

/** Cash flow's default From for a range ending on `end`: the trailing twelve monthly columns. */
const trailingYear = monthsBack(12);

/** Defaults: Insights (year-over-year) is the landing tab; bs as-of today, P&L this year, cf/nw last 12 months. */
export function defaultReportParams(now: ISODate = today()): ReportParams {
    const year = now.slice(0, 4);
    const ins = insightsPresetRange(DEFAULT_INSIGHTS_PRESET, now);
    return {
        tab: "insights",
        asOf: now,
        bsFrom: trailingYear(now),
        from: yearStart(now),
        to: `${year}-12-31`,
        // The first of the month eleven months back through today: the same
        // twelve monthly columns the old End + 12 Periods default drew.
        cfFrom: trailingYear(now),
        cfTo: now,
        end: now,
        interval: "monthly",
        count: 12,
        // Shared by cf/nw/budget, and by nothing else: neither statement reads
        // `depth` any more (see TAB_CONTROLS.bs and .is — both are grouped and
        // both ask the engine for an unclamped report). It was raised from 2 to
        // 3 for the balance sheet's sake and is left there deliberately —
        // moving it back would change what the period reports show, which is a
        // separate decision from removing a control from two tabs.
        depth: 3,
        isDepth: null,
        isBudget: false,
        empty: false,
        commodities: unchosenChoices(),
        insStart: ins.start,
        insEnd: ins.end,
    };
}

// --- The end date shared across tabs ----------------------------------------
// The reports page remembers the end date the user last set on any tab and
// moves the next tab it opens to it, so a balance sheet as of 2026-09-30 is
// followed by a P&L and a cash flow through 2026-09-30 without re-picking the
// date (see `stores/reportsEnd.ts` for the memory, the page for the wiring).
// Only the END is shared; a tab's start follows the rule in `alignToEnd`.

type EndKey = "asOf" | "to" | "cfTo" | "end" | "insEnd";
type StartKey = "from" | "cfFrom" | "bsFrom" | "insStart";

/** Each tab's end-date param, or `null` for a tab with no date control (Subscriptions, Custom). */
const END_KEYS: Record<ReportTab, EndKey | null> = {
    insights: "insEnd",
    bs: "asOf",
    is: "to",
    cf: "cfTo",
    nw: "end",
    accounts: "cfTo",
    subs: null,
    custom: null,
};

/** The URL params that carry each tab's end (cash flow also reads its legacy `end`). */
const END_URL_PARAMS: Record<ReportTab, readonly string[]> = {
    insights: ["iend"],
    bs: ["asof"],
    is: ["to"],
    cf: ["to", "end"],
    nw: ["end"],
    accounts: ["to"],
    subs: [],
    custom: [],
};

/**
 * Each ranged tab's start param and the start rules RELATIVE to the end that it
 * knows, the first being its default: the P&L's year to date, cash flow's
 * trailing twelve months, and one rule per Insights preset (each a whole-month
 * span ending with the end's month; the default, year over year, first).
 */
const START_RULES: Partial<Record<ReportTab, {key: StartKey; rules: readonly ((end: ISODate) => ISODate)[]}>> = {
    is: {key: "from", rules: [yearStart]},
    // The balance sheet's multi-period start, kept in step with As of whether or
    // not the mode is on, so switching it on reads the trailing year to As of.
    bs: {key: "bsFrom", rules: [trailingYear]},
    cf: {key: "cfFrom", rules: [trailingYear]},
    accounts: {key: "cfFrom", rules: [trailingYear]},
    insights: {
        key: "insStart",
        // INSIGHTS_PRESETS lists the default (year over year) first.
        rules: INSIGHTS_PRESETS.map((preset) => monthsBack(preset.spanMonths)),
    },
};

/** The active end date of `tab` in `p`, or `null` when the tab has none. */
export function tabEnd(p: ReportParams, tab: ReportTab): ISODate | null {
    const key = END_KEYS[tab];
    return key === null ? null : p[key];
}

/** Whether a reports URL names the end date of the tab it opens (a deep link's end beats a remembered one). */
export function searchNamesEnd(search: string): boolean {
    const q = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    const rawTab = q.get("tab");
    if (rawTab === null || !isTab(rawTab)) return false;
    return END_URL_PARAMS[rawTab].some((name) => {
        const value = q.get(name);
        return value !== null && isIsoDate(value);
    });
}

/**
 * The params that move `tab` to end on `end`: `{}` when it has no end or
 * already ends there.
 *
 * A ranged tab's start is not shared; it is decided like this:
 * 1. If it stands in one of the tab's relative relationships to the OLD end
 *    (P&L: January 1 of its year; cash flow: twelve monthly columns; Insights:
 *    a preset's whole-month span), it keeps that relationship to the new end.
 *    The defaults are all relative, so an untouched P&L moved to 2026-09-30
 *    reads 2026-01-01..2026-09-30.
 * 2. Otherwise the user chose it, and it is kept while it is still on or
 *    before the new end.
 * 3. Otherwise (it would invert the range) it falls back to the tab's default
 *    relative to the new end.
 *
 * Pure: no clock, every date comes from `p` and `end`.
 */
export function alignToEnd(p: ReportParams, tab: ReportTab, end: ISODate): Partial<ReportParams> {
    const endKey = END_KEYS[tab];
    if (endKey === null || p[endKey] === end) return {};
    const patch: Partial<ReportParams> = {[endKey]: end};
    const start = START_RULES[tab];
    if (start === undefined) return patch;
    const oldEnd = p[endKey];
    const oldStart = p[start.key];
    const relative = start.rules.find((rule) => rule(oldEnd) === oldStart);
    if (relative !== undefined) patch[start.key] = relative(end);
    else if (oldStart > end) patch[start.key] = start.rules[0](end);
    return patch;
}

/** Serialize the ACTIVE tab's params to a query string (no leading "?"). */
export function paramsToSearch(p: ReportParams): string {
    const q = new URLSearchParams();
    q.set("tab", p.tab);
    if (p.tab === "insights") {
        q.set("istart", p.insStart);
        q.set("iend", p.insEnd);
        tabChoiceToSearch("insights", p.commodities, q);
        return q.toString();
    }
    const c = TAB_CONTROLS[p.tab];
    if (c.asOf) q.set("asof", p.asOf);
    if (c.asOfFrom) {
        // Single date writes nothing more, so its URL is the one it always was.
        if (bsMultiPeriod(p)) {
            q.set("from", p.bsFrom);
            q.set("interval", p.interval);
        }
        if (hasCommodityChoice(p.tab)) tabChoiceToSearch(p.tab, p.commodities, q);
        return q.toString();
    }
    if (c.range) {
        const keys = rangeKeys(p.tab);
        q.set("from", p[keys.from]);
        q.set("to", p[keys.to]);
    }
    if (c.end) q.set("end", p.end);
    if (c.intervals.length > 0) q.set("interval", p.interval);
    if (c.count) q.set("count", String(p.count));
    // The P&L's `depth` is its own, absent = unlimited.
    if (c.depth && p.tab === "is") {
        if (p.isDepth !== null) q.set("depth", String(p.isDepth));
    } else if (c.depth) q.set("depth", String(p.depth));
    if (c.budget && p.isBudget) q.set("budget", "1");
    if (p.tab === "accounts") q.set("empty", p.empty ? "1" : "0");
    if (hasCommodityChoice(p.tab)) tabChoiceToSearch(p.tab, p.commodities, q);
    return q.toString();
}

// --- The Commodities choice in the URL -------------------------------------

/** Every URL param that states a Commodities choice. The old Accounts `as` counted only beside its `commodity`. */
const COMMODITY_URL_PARAMS = ["in", "cost", "only", "except", "commodity"] as const;

/**
 * Write `tab`'s choice into `q`. Nothing chosen writes nothing, so As recorded
 * on a tab that opens in the main money says so: `show=recorded`.
 */
function tabChoiceToSearch(tab: CommodityTab, choices: CommodityChoices, q: URLSearchParams): void {
    const choice = choices[tab];
    if (choice === null) return;
    if (opensInMainMoney(tab) && isAsRecorded(choice)) q.set("show", "recorded");
    else commodityChoiceToSearch(choice, q);
}

/** The choice a link to `tab` states, or null when it states none. */
function tabChoiceFromSearch(tab: CommodityTab, q: URLSearchParams): CommodityChoice | null {
    return searchCommodityChoice(q) ?? (opensInMainMoney(tab) && q.get("show") === "recorded" ? AS_RECORDED : null);
}

/**
 * Write `choice` into `q`: `in=₹`, `cost=1`, and `only=$,€` or `except=POINTS`
 * (sorted, comma-separated). "As recorded" writes nothing.
 */
export function commodityChoiceToSearch(choice: CommodityChoice, q: URLSearchParams): void {
    if (choice.showIn !== null) q.set("in", choice.showIn);
    if (choice.atCost) q.set("cost", "1");
    if (isOnly(choice)) {
        if (choice.only.length > 0) q.set("only", listKey(choice.only));
    } else if (choice.except.length > 0) q.set("except", listKey(choice.except));
}

/**
 * The choice a URL states, or null when it states none (the remembered
 * choice applies then). `only` wins over `except`, as on the engine. An
 * Accounts link from before the control, `commodity=X&as=Y`, reads as
 * `only=X&in=Y`.
 */
export function searchCommodityChoice(q: URLSearchParams): CommodityChoice | null {
    if (!COMMODITY_URL_PARAMS.some((name) => q.has(name))) return null;
    const legacy = q.get("commodity");
    if (legacy !== null && !q.has("only") && !q.has("except")) {
        return cleanCommodityChoice({showIn: q.get("in") ?? q.get("as"), atCost: q.get("cost") === "1", only: [legacy]});
    }
    const only = q.get("only");
    const except = q.get("except");
    return cleanCommodityChoice({
        showIn: q.get("in"),
        atCost: q.get("cost") === "1",
        ...(only !== null ? {only: parseList(only)} : {except: except === null ? [] : parseList(except)}),
    });
}

const isTab = (v: string): v is ReportTab => (TAB_ORDER as string[]).includes(v);
const isInterval = (v: string): v is ReportInterval => (ACCOUNT_INTERVALS as string[]).includes(v);

function parseDate(v: string | null, fallback: ISODate): ISODate {
    return v !== null && isIsoDate(v) ? v : fallback;
}

/**
 * The interval a URL asks of `tab`: its own value when the tab offers it (any
 * grain at all on a tab with no Interval control, so decoding stays un-gated),
 * otherwise a fallback.
 *
 * The P&L's fallback is Total, not `dflt`: a P&L link with no `interval`
 * predates the control, and what it showed was the Total statement. Every
 * other tab keeps `dflt.interval` as it always did, unless that grain is not
 * on offer (net worth has no Total).
 */
function parseInterval(raw: string | null, tab: ReportTab, dflt: ReportParams): ReportInterval {
    const offered = TAB_CONTROLS[tab].intervals;
    if (raw !== null && isInterval(raw) && (offered.length === 0 || offered.includes(raw))) return raw;
    // The P&L and the balance sheet both predate their Interval control, and
    // what an older link showed was the one-column report.
    if (tab === "is" || tab === "bs") return "total";
    return offered.length === 0 || offered.includes(dflt.interval) ? dflt.interval : TAB_DEFAULTS[tab].interval;
}

/**
 * Cash flow's range from a URL. `from`/`to` when present; otherwise a link
 * from before the range existed (`end` + `count`, no `from`) is translated to
 * the range it drew — the first day of its oldest bucket through `end` — so a
 * bookmark keeps showing the same columns.
 */
function cashFlowRange(q: URLSearchParams, interval: ReportInterval, dflt: ReportParams): {cfFrom: ISODate; cfTo: ISODate} {
    const legacy = q.get("from") === null && (q.get("end") !== null || q.get("count") !== null);
    if (legacy && interval !== "total") {
        const end = parseDate(q.get("end"), dflt.end);
        const count = clampedInt(q.get("count"), 1, MAX_COUNT, TAB_DEFAULTS.cf.count);
        return {cfFrom: bucketStart(lastNBuckets(end, interval, count)[0]), cfTo: end};
    }
    return {cfFrom: parseDate(q.get("from"), dflt.cfFrom), cfTo: parseDate(q.get("to"), dflt.cfTo)};
}

/** `dflt` with the active tab's choice replaced by the one the URL states, when it states one. */
function commoditiesFromSearch(q: URLSearchParams, tab: ReportTab, dflt: CommodityChoices): CommodityChoices {
    if (!hasCommodityChoice(tab)) return dflt;
    const stated = tabChoiceFromSearch(tab, q);
    return stated === null ? dflt : {...dflt, [tab]: stated};
}

/**
 * `followRemembered` for every view at once: the views whose remembered
 * choice changed take it, and the rest keep what they show. Returns `shown`
 * itself when no view moved, as on a reconnect.
 */
export function followRememberedChoices(shown: CommodityChoices, before: CommodityChoices, after: CommodityChoices): CommodityChoices {
    const moved = COMMODITY_VIEWS.filter((view) => followRemembered(shown[view], before[view], after[view]) !== shown[view]);
    if (moved.length === 0) return shown;
    return Object.freeze({...shown, ...Object.fromEntries(moved.map((view) => [view, after[view]]))});
}

/** A P&L link's `depth`: null (unlimited) when absent or malformed. 0 is the sentinel, below the clamp's floor of 1. */
function isDepthParam(q: URLSearchParams): number | null {
    const depth = clampedInt(q.get("depth"), 1, 99, 0);
    return depth === 0 ? null : depth;
}

/** Parse a query string (with or without leading "?"); absent/malformed params fall back to `dflt`. */
export function searchToParams(search: string, dflt: ReportParams): ReportParams {
    const q = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    const rawTab = q.get("tab");
    const tab = rawTab !== null && isTab(rawTab) ? rawTab : dflt.tab;
    const interval = parseInterval(q.get("interval"), tab, dflt);
    // `from`/`to` name the ACTIVE tab's range: cash flow's own pair on the cf
    // tab, the balance sheet's multi-period start on bs, the P&L's everywhere
    // else (where, as before, they are not gated).
    const cf = sharesCashFlowRange(tab);
    const bs = tab === "bs";
    const asOf = parseDate(q.get("asof"), dflt.asOf);
    return {
        tab,
        asOf,
        // Absent: the trailing year to THIS link's As of, as the controls would
        // have set it, rather than to today's.
        bsFrom: bs ? parseDate(q.get("from"), trailingYear(asOf)) : dflt.bsFrom,
        from: cf || bs ? dflt.from : parseDate(q.get("from"), dflt.from),
        to: cf || bs ? dflt.to : parseDate(q.get("to"), dflt.to),
        ...(cf ? cashFlowRange(q, interval, dflt) : {cfFrom: dflt.cfFrom, cfTo: dflt.cfTo}),
        end: parseDate(q.get("end"), dflt.end),
        interval,
        count: clampedInt(q.get("count"), 1, MAX_COUNT, dflt.count),
        // On the P&L, `depth` is the P&L's own.
        depth: tab === "is" ? dflt.depth : clampedInt(q.get("depth"), 1, 99, dflt.depth),
        isDepth: tab === "is" ? isDepthParam(q) : dflt.isDepth,
        isBudget: tab === "is" ? q.get("budget") === "1" : dflt.isBudget,
        empty: tab === "accounts" ? q.get("empty") === "1" : dflt.empty,
        // The URL states the active tab's choice only; the others keep theirs.
        commodities: commoditiesFromSearch(q, tab, dflt.commodities),
        insStart: parseDate(q.get("istart"), dflt.insStart),
        insEnd: parseDate(q.get("iend"), dflt.insEnd),
    };
}

// --- The Budget tab's old address -------------------------------------------

/**
 * The `/budget` query a `?tab=budget` reports URL should be forwarded to, or
 * `null` when this URL is not one.
 *
 * Budget was a report tab for several releases and is its own route now. A
 * bookmark or a shared link still naming it must not quietly land on Insights,
 * which is where an unknown `tab` value otherwise falls back to.
 *
 * Here rather than in the page for two reasons: this is testable arithmetic with
 * no router around it (the same split `filters/journalTarget.ts` makes), and
 * `URLSearchParams` is a mutable built-in the SPA's lint rules keep out of
 * `.svelte` files.
 */
export function budgetRedirect(search: string): string | null {
    const query = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    if (query.get("tab") !== "budget") return null;
    // Everything except the tab itself: `from`, `to` and `depth` are exactly the
    // params the Budget route still honours, so the forwarded link shows the same
    // budget the old one did.
    query.delete("tab");
    const carried = query.toString();
    return carried === "" ? "" : `?${carried}`;
}

// --- hledger.conf's `--depth` -------------------------

/**
 * The hledger command whose `--depth` seeds each tab's depth control: Cash
 * Flow's `[cashflow]`, and `[balance]` for Accounts (hledger's `balance`) and
 * Net Worth (its `balance --historical` over assets and liabilities). The
 * P&L's own depth has its own seed (`confIsDepth`), and the Balance Sheet has
 * no depth control: its section's depth decides which groups start open (see
 * `confDepth.ts`).
 */
const CONF_DEPTH_COMMAND: Partial<Record<ReportTab, DepthCommand>> = {cf: "cashflow", nw: "balance", accounts: "balance"};

/**
 * The depth control's default on `tab` from the config file in force: its
 * command's plain `--depth N`, clamped to the control's range, or null when
 * the tab has no such control or the file sets none. A `depth=` in the URL
 * still wins; the page applies this only when the URL named none.
 */
export function confDepthDefault(tab: ReportTab, effective: Readonly<Record<DepthCommand, DepthSpec>> | null): number | null {
    const command = CONF_DEPTH_COMMAND[tab];
    const all = command === undefined || effective === null ? null : effective[command].all;
    return all === null ? null : Math.min(Math.max(all, 1), 99);
}

/**
 * The P&L's depth from hledger.conf's `[incomestatement] --depth N` (the other
 * tabs' rule, applied to the P&L): clamped like the URL's, or null when the file
 * sets none. The page seeds the slider with it once per config revision, never
 * on a tab switch, and a URL `depth=` on a P&L link wins.
 */
export function confIsDepth(effective: Readonly<Record<DepthCommand, DepthSpec>> | null): number | null {
    const all = effective === null ? null : effective.incomestatement.all;
    return all === null ? null : Math.min(Math.max(all, 1), 99);
}

/** Whether a reports URL names a depth. */
export function searchNamesDepth(search: string): boolean {
    const q = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    return q.get("depth") !== null;
}
