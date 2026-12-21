// The Projections tab's params ⇄ URL-query codec.
//
// Modelled on `#lib/budget/params.ts`, which is the worked example of a
// standalone feature route owning its own codec. Pure module (no Svelte/DOM
// imports) so the round trip is unit-testable under node.
//
// Scheme: `?tab=cash|bs|is|cf|accounts|journal&interval=&count=&lookback=&depth=
// &empty=0|1&compare=0|1&show=all|income|liability|…|oneoff|…`, plus the
// Commodities choice as the reports codec writes it (`in`, `cost`, `only`,
// `except`, nothing for As recorded). `show` is the scenario list's filter chip
// (one per account type since 2026-10-29), view state like the rest. `compare`
// is the Compare vs actuals checkbox, kept at `1` while Actuals is 0 so raising
// Actuals brings the comparison back. All are written in full, never only the non-defaults, so a
// shared or reloaded URL reproduces the same readings — the reports codec's
// rule, for the reason it gives there. `empty` is the Accounts tab's toggle;
// it is kept while another tab is open, so switching back finds it as it was.
// (An `accounts=change|balance` from before 2026-10-28, when the tab had a
// Change/Balance switch, is ignored: each section now reads its own way.)
//
// `cash` is the Runway tab's value, unchanged since it was "Cash & runway", so
// old links keep working. The statements take the Reports tab's own codes.
// `net` and `worth` (the Net income and Net worth readings the statements replaced)
// are no longer tabs: an old link naming one opens the default, Runway.
//
// The SCENARIO is deliberately not in the URL. It is a table of money with
// account names in it, a query string is the one part of a page that gets pasted
// into chat windows and server logs, and the file save is the durable home
// the ask actually asked for.

import {AS_RECORDED, type CommodityChoice} from "#lib/components/commodityChoice.js";
import {MAX_COUNT, commodityChoiceToSearch, searchCommodityChoice, type PeriodInterval} from "#lib/reports/ui/params.js";
import {clampedInt, oneOf} from "#lib/url/params.js";
import {ENTRY_FILTERS, type EntryFilter} from "./entries";

/** Which reading the bottom half is showing. */
export type ProjectionTab = "cash" | "bs" | "is" | "cf" | "accounts" | "journal";

/**
 * In strip order, which is also the digit order (1–6).
 *
 * Runway first: it is the one reading only this tab has, and the question the
 * tab is most often opened to answer. The three statements follow in the
 * Reports tab's own order, then the two raw readings the statements are built
 * from: every account per period (`hledger balance`) and the generated
 * transactions themselves (`hledger print --forecast`).
 */
export const PROJECTION_TABS: readonly ProjectionTab[] = ["cash", "bs", "is", "cf", "accounts", "journal"];

export const PROJECTION_TAB_LABELS: Record<ProjectionTab, string> = {
    cash: "Runway",
    bs: "Balance sheet",
    is: "Income statement",
    cf: "Cash flow",
    accounts: "Accounts",
    journal: "Journal",
};

/** The Projections tab's URL state. */
export interface ProjectionParams {
    tab: ProjectionTab;
    interval: PeriodInterval;
    /** How many buckets forward to project. */
    count: number;
    /** How many full ACTUAL periods the statements show before the forecast. `0` is allowed. */
    lookback: number;
    /** The roll-up depth of the income statement's rows, the cash flow statement's lines and the Accounts rows. Never clamps the totals. */
    depth: number;
    /** The Accounts tab: whether declared and known accounts with nothing in any column are rows too. */
    empty: boolean;
    /** The scenario list's filter chip. */
    show: EntryFilter;
    /** Compare vs actuals. Takes effect only with `lookback > 0` ({@link compareActive}). */
    compare: boolean;
    /** The income statement's Commodities choice. As recorded unless a link or the remembered choice says. */
    commodities: CommodityChoice;
}

/**
 * The horizon the tab opens on: **monthly × 24**.
 *
 * Two years is the span a runway question is usually asked over — long enough
 * for a hiring ramp or a rent review to show up, short enough that a monthly
 * bucket is still legible — and it is well inside `MAX_COUNT`.
 */
export const DEFAULT_PROJECTION_INTERVAL: PeriodInterval = "monthly";
export const DEFAULT_PROJECTION_COUNT = 24;

/** Two full periods back — enough to see where the forecast starts from. */
export const DEFAULT_PROJECTION_LOOKBACK = 2;

/**
 * Depth 2, not the reports' 3.
 *
 * The seed writes its unbudgeted categories at the page's depth, so this is also the depth a first visit SEEDS at:
 * `expenses:housing`, one row per category, rather than every leaf of a deep
 * chart of accounts. Depth 2 keeps a first table short enough to read, and a
 * user who wants finer rows moves the slider and re-seeds.
 */
export const DEFAULT_PROJECTION_DEPTH = 2;

/**
 * Defaults: runway, monthly × 24 with two periods of actuals, depth 2; the
 * Accounts tab with empty accounts hidden; the income statement as recorded,
 * or in `commodities` (the remembered choice).
 */
export function defaultProjectionParams(commodities: CommodityChoice = AS_RECORDED): ProjectionParams {
    return {
        tab: "cash",
        interval: DEFAULT_PROJECTION_INTERVAL,
        count: DEFAULT_PROJECTION_COUNT,
        lookback: DEFAULT_PROJECTION_LOOKBACK,
        depth: DEFAULT_PROJECTION_DEPTH,
        empty: false,
        show: "all",
        compare: false,
        commodities,
    };
}

/** Whether the readings are comparing: the box is ticked AND there is an actual period to compare. */
export function compareActive(params: Pick<ProjectionParams, "compare" | "lookback">): boolean {
    return params.compare && params.lookback > 0;
}

/** Serialize to a query string (no leading "?"). */
export function projectionParamsToSearch(params: ProjectionParams): string {
    const q = new URLSearchParams();
    q.set("tab", params.tab);
    q.set("interval", params.interval);
    q.set("count", String(params.count));
    q.set("lookback", String(params.lookback));
    q.set("depth", String(params.depth));
    q.set("empty", params.empty ? "1" : "0");
    q.set("show", params.show);
    q.set("compare", params.compare ? "1" : "0");
    commodityChoiceToSearch(params.commodities, q);
    return q.toString();
}

const INTERVALS: readonly PeriodInterval[] = ["monthly", "quarterly", "yearly"];

/**
 * Parse a query string (with or without a leading "?"); absent or malformed
 * params fall back to `dflt`.
 *
 * Every field is validated against its own vocabulary or range rather than
 * merely typechecked: a stale link naming a tab that no longer exists would
 * otherwise render an empty box with no control on screen to get back out of it.
 */
export function searchToProjectionParams(search: string, dflt: ProjectionParams): ProjectionParams {
    const q = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
    return {
        tab: oneOf(PROJECTION_TABS, q.get("tab"), dflt.tab),
        interval: oneOf(INTERVALS, q.get("interval"), dflt.interval),
        count: clampedInt(q.get("count"), 1, MAX_COUNT, dflt.count),
        lookback: clampedInt(q.get("lookback"), 0, MAX_COUNT, dflt.lookback),
        depth: clampedInt(q.get("depth"), 1, 99, dflt.depth),
        empty: oneOf(["0", "1"], q.get("empty"), dflt.empty ? "1" : "0") === "1",
        show: oneOf(ENTRY_FILTERS, q.get("show"), dflt.show),
        compare: oneOf(["0", "1"], q.get("compare"), dflt.compare ? "1" : "0") === "1",
        commodities: searchCommodityChoice(q) ?? dflt.commodities,
    };
}
