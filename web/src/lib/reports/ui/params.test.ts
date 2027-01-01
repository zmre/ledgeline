import {describe, expect, it} from "vitest";
import {AS_RECORDED, type CommodityChoice} from "#lib/components/commodityChoice.js";
import {
    MAIN_MONEY_VIEWS,
    COMMODITY_TABS,
    commodityChoiceToSearch,
    hasCommodityChoice,
    searchCommodityChoice,
    controlsSummary,
    alignToEnd,
    budgetRedirect,
    confDepthDefault,
    confIsDepth,
    defaultReportParams,
    followRememberedChoices,
    intervalLabel,
    isDepthFromSlider,
    isDepthShown,
    MAX_COUNT,
    paramsToSearch,
    rangeKeys,
    searchNamesDepth,
    searchNamesEnd,
    searchToParams,
    TAB_CONTROLS,
    TAB_DEFAULTS,
    TAB_LABELS,
    TAB_ORDER,
    tabEnd,
    unconvertedLabel,
    type CommodityTab,
    type ReportParams,
    type ReportTab,
    unchosenChoices,
} from "./params";

const DFLT = defaultReportParams("2026-07-08");

describe("UNIT reports/ui/params", () => {
    describe("defaultReportParams", () => {
        it("uses today for point-in-time dates and the calendar year for the P&L range", () => {
            expect(DFLT).toEqual({
                // Insights is the landing tab, seeded with the year-over-year span
                // (24 complete months ending with the last full month).
                tab: "insights",
                asOf: "2026-07-08",
                // The balance sheet's multi-period start: the trailing twelve
                // months to As of, inert while the sheet is on a single date.
                bsFrom: "2025-08-01",
                from: "2026-01-01",
                to: "2026-12-31",
                // Cash flow's own range: the first of the month eleven months
                // back through today — the twelve monthly columns the old End +
                // 12 Periods default drew.
                cfFrom: "2025-08-01",
                cfTo: "2026-07-08",
                end: "2026-07-08",
                interval: "monthly",
                count: 12,
                // Shared by cf and nw. Neither statement reads it: both tabs
                // ask the engine for an unclamped report.
                depth: 3,
                // The P&L's own depth: unlimited until someone slides it.
                isDepth: null,
                isBudget: false,
                empty: false,
                // The balance sheet, P&L and Accounts each read as recorded
                // until a choice is made (or remembered).
                commodities: unchosenChoices(),
                insStart: "2024-07-01",
                insEnd: "2026-06-30",
            });
        });
    });

    describe("paramsToSearch", () => {
        it("writes only the active tab's params, in full", () => {
            expect(paramsToSearch(DFLT)).toBe("tab=insights&istart=2024-07-01&iend=2026-06-30");
            // No `depth` on bs or is: the slider is gone from both statements
            // and each requests an unclamped report, so the URL has nothing to
            // say about depth. The P&L keeps its RANGE — that is the one thing a
            // report about a period cannot infer.
            expect(paramsToSearch({...DFLT, tab: "bs", interval: "total"})).toBe("tab=bs&asof=2026-07-08");
            // Multi-period adds its start and grain, and nothing else.
            expect(paramsToSearch({...DFLT, tab: "bs", interval: "quarterly", bsFrom: "2025-01-01"})).toBe(
                "tab=bs&asof=2026-07-08&from=2025-01-01&interval=quarterly"
            );
            // The P&L writes its depth only when one is set: absent is unlimited.
            expect(paramsToSearch({...DFLT, tab: "is", interval: "total"})).toBe("tab=is&from=2026-01-01&to=2026-12-31&interval=total");
            expect(paramsToSearch({...DFLT, tab: "is", interval: "total", isDepth: 2})).toBe("tab=is&from=2026-01-01&to=2026-12-31&interval=total&depth=2");
            // Cash flow writes ITS OWN range as from/to, and no end or count.
            expect(paramsToSearch({...DFLT, tab: "cf"})).toBe("tab=cf&from=2025-08-01&to=2026-07-08&interval=monthly&depth=3");
            expect(paramsToSearch({...DFLT, tab: "nw"})).toBe("tab=nw&end=2026-07-08&interval=monthly&count=12&depth=3");
            // Subscriptions scan a fixed trailing window, so the tab is all there is to restore.
            expect(paramsToSearch({...DFLT, tab: "subs"})).toBe("tab=subs");
        });
    });

    describe("searchToParams", () => {
        it("round-trips every tab", () => {
            for (const tab of TAB_ORDER) {
                const params: ReportParams = {
                    ...DFLT,
                    tab,
                    asOf: "2025-03-31",
                    bsFrom: "2024-04-15",
                    from: "2025-01-01",
                    to: "2025-06-30",
                    cfFrom: "2024-10-15",
                    cfTo: "2025-03-31",
                    end: "2025-12-31",
                    interval: "quarterly",
                    count: 8,
                    depth: 3,
                    isDepth: 4,
                };
                const parsed = searchToParams(paramsToSearch(params), DFLT);
                const config = TAB_CONTROLS[tab];
                expect(parsed.tab).toBe(tab);
                if (config.asOf) expect(parsed.asOf).toBe(params.asOf);
                if (config.asOfFrom) expect(parsed.bsFrom).toBe(params.bsFrom);
                const keys = rangeKeys(tab);
                if (config.range) expect([parsed[keys.from], parsed[keys.to]]).toEqual([params[keys.from], params[keys.to]]);
                if (config.end) expect(parsed.end).toBe(params.end);
                if (config.intervals.length > 0) expect(parsed.interval).toBe(params.interval);
                if (config.count) expect(parsed.count).toBe(params.count);
                if (config.depth && tab === "is") expect(parsed.isDepth).toBe(params.isDepth);
                else if (config.depth) expect(parsed.depth).toBe(params.depth);
            }
        });

        it("falls back to defaults for absent params (leading ? tolerated)", () => {
            expect(searchToParams("?tab=nw", DFLT)).toEqual({...DFLT, tab: "nw"});
            expect(searchToParams("", DFLT)).toEqual(DFLT);
        });

        it("ignores malformed values", () => {
            const parsed = searchToParams("tab=bogus&asof=07/08/2026&interval=hourly&count=zero&depth=-3", DFLT);
            expect(parsed).toEqual(DFLT);
        });

        it("still loads a bookmarked ?tab=bs&depth=N from before the slider was removed", () => {
            // Decoding is deliberately NOT tab-gated, so a stale `depth` lands
            // in the shared field instead of erroring. The balance sheet ignores
            // it, and the next URL mirror drops it — a saved link keeps working.
            const parsed = searchToParams("tab=bs&asof=2026-07-08&depth=3", DFLT);
            expect(parsed.tab).toBe("bs");
            expect(parsed.asOf).toBe("2026-07-08");
            expect(parsed.depth).toBe(3);
            expect(paramsToSearch(parsed)).toBe("tab=bs&asof=2026-07-08");
        });

        it("reads a balance-sheet link with no interval as the single-date sheet it always was", () => {
            const old = searchToParams("tab=bs&asof=2026-03-31", DFLT);
            expect([old.interval, old.asOf]).toEqual(["total", "2026-03-31"]);
            expect(paramsToSearch(old)).toBe("tab=bs&asof=2026-03-31");
            // An unknown grain is the single date too, not the shared monthly default.
            expect(searchToParams("tab=bs&interval=hourly", DFLT).interval).toBe("total");
            expect(searchToParams("tab=bs&interval=total", DFLT).interval).toBe("total");
        });

        it("offers daily and weekly on the Accounts tab only", () => {
            expect(searchToParams("tab=accounts&interval=daily", DFLT).interval).toBe("daily");
            expect(searchToParams("tab=accounts&interval=weekly", DFLT).interval).toBe("weekly");
            expect(searchToParams("tab=cf&interval=daily", DFLT).interval).not.toBe("daily");
            expect(searchToParams("tab=is&interval=weekly", DFLT).interval).toBe("total");
            expect(searchToParams("tab=bs&interval=daily", DFLT).interval).toBe("total");
            expect(searchToParams("tab=nw&interval=weekly", DFLT).interval).not.toBe("weekly");
        });

        it("reads a multi-period balance sheet's start and grain, defaulting the start to the trailing year", () => {
            const multi = searchToParams("tab=bs&asof=2026-03-31&from=2025-01-01&interval=monthly", DFLT);
            expect([multi.bsFrom, multi.asOf, multi.interval]).toEqual(["2025-01-01", "2026-03-31", "monthly"]);
            // `from` on the bs tab is the sheet's own start: the P&L's range is untouched.
            expect([multi.from, multi.to]).toEqual([DFLT.from, DFLT.to]);
            // No `from`: twelve monthly columns ending with THIS link's As of.
            expect(searchToParams("tab=bs&asof=2026-03-31&interval=yearly", DFLT).bsFrom).toBe("2025-04-01");
            // And the P&L's own `from` never lands in the sheet's.
            expect(searchToParams("tab=is&from=2025-01-01&to=2025-06-30", DFLT).bsFrom).toBe(DFLT.bsFrom);
        });

        it("reads a P&L link's depth as the P&L's own, never the shared one", () => {
            const parsed = searchToParams("tab=is&from=2025-01-01&to=2025-06-30&depth=4", DFLT);
            expect(parsed.tab).toBe("is");
            expect([parsed.from, parsed.to]).toEqual(["2025-01-01", "2025-06-30"]);
            expect(parsed.isDepth).toBe(4);
            expect(parsed.depth).toBe(DFLT.depth);
            expect(paramsToSearch(parsed)).toBe("tab=is&from=2025-01-01&to=2025-06-30&interval=total&depth=4");
            // Absent or malformed: unlimited.
            expect(searchToParams("tab=is&from=2025-01-01", DFLT).isDepth).toBeNull();
            expect(searchToParams("tab=is&depth=deep", DFLT).isDepth).toBeNull();
            // Another tab's depth never becomes the P&L's.
            expect(searchToParams("tab=cf&depth=2", DFLT).isDepth).toBeNull();
        });

        it("round-trips the P&L's Budget column as budget=1, and only on the P&L", () => {
            const parsed = searchToParams("tab=is&from=2025-01-01&to=2025-06-30&budget=1", DFLT);
            expect(parsed.isBudget).toBe(true);
            expect(paramsToSearch(parsed)).toBe("tab=is&from=2025-01-01&to=2025-06-30&interval=total&budget=1");
            // Off writes nothing, so every older P&L link is unchanged.
            expect(paramsToSearch({...parsed, isBudget: false})).toBe("tab=is&from=2025-01-01&to=2025-06-30&interval=total");
            expect(searchToParams("tab=is&budget=yes", DFLT).isBudget).toBe(false);
            // No other tab offers it, reads it or writes it.
            expect(searchToParams("tab=cf&budget=1", DFLT).isBudget).toBe(false);
            expect(paramsToSearch({...DFLT, tab: "cf", isBudget: true})).not.toContain("budget");
            expect(TAB_ORDER.filter((tab) => TAB_CONTROLS[tab].budget)).toEqual(["is"]);
        });

        it("shows a depth slider on the period tabs and the P&L, not on the balance sheet", () => {
            // The control is driven off this config (`ReportControls` renders it
            // `{#if config.depth}`).
            expect(TAB_CONTROLS.bs.depth).toBe(false);
            expect(TAB_CONTROLS.is.depth).toBe(true);
            expect(TAB_CONTROLS.is.range).toBe(true);
            expect([TAB_CONTROLS.cf.depth, TAB_CONTROLS.nw.depth]).toEqual([true, true]);
        });

        it("reads a P&L link with no interval as the Total statement it always showed", () => {
            // The Interval control is new on this tab; every older P&L
            // link has no `interval`, and what it showed was one column against
            // the prior period — not the shared default's monthly columns.
            expect(searchToParams("tab=is&from=2025-01-01&to=2025-06-30", DFLT).interval).toBe("total");
            expect(searchToParams("tab=is&from=2025-01-01&to=2025-06-30&interval=quarterly", DFLT).interval).toBe("quarterly");
            expect(searchToParams("tab=is&interval=hourly", DFLT).interval).toBe("total");
        });

        it("never gives net worth a Total, which it does not offer", () => {
            // Summing point-in-time snapshots means nothing, so `total` on the nw
            // tab falls back to the default exactly as an unknown value would.
            expect(searchToParams("tab=nw&interval=total", DFLT).interval).toBe(DFLT.interval);
            expect(searchToParams("tab=nw&interval=yearly", DFLT).interval).toBe("yearly");
        });

        it("translates a cash-flow link from before From/To into the range it drew", () => {
            // `end` + `count` (+ interval) named the last N buckets ending with
            // the one containing `end`; the same columns are the range from the
            // oldest bucket's first day through `end`.
            const monthly = searchToParams("tab=cf&end=2026-07-08&interval=monthly&count=12&depth=2", DFLT);
            expect([monthly.cfFrom, monthly.cfTo, monthly.interval, monthly.depth]).toEqual(["2025-08-01", "2026-07-08", "monthly", 2]);
            const quarterly = searchToParams("tab=cf&end=2026-05-20&interval=quarterly&count=4", DFLT);
            expect([quarterly.cfFrom, quarterly.cfTo]).toEqual(["2025-07-01", "2026-05-20"]);
            // A count alone still counts back from the default end.
            const counted = searchToParams("tab=cf&count=3", DFLT);
            expect([counted.cfFrom, counted.cfTo]).toEqual(["2026-05-01", "2026-07-08"]);
            // And the next URL mirror writes the new shape.
            expect(paramsToSearch(monthly)).toBe("tab=cf&from=2025-08-01&to=2026-07-08&interval=monthly&depth=2");
        });

        it("keeps the P&L's range and cash flow's apart", () => {
            // from/to name the ACTIVE tab's range, so a cash-flow link cannot
            // overwrite the P&L's calendar year, or the reverse.
            const cf = searchToParams("tab=cf&from=2026-02-01&to=2026-03-31&interval=total", DFLT);
            expect([cf.cfFrom, cf.cfTo, cf.interval]).toEqual(["2026-02-01", "2026-03-31", "total"]);
            expect([cf.from, cf.to]).toEqual([DFLT.from, DFLT.to]);
            const is = searchToParams("tab=is&from=2026-02-01&to=2026-03-31", DFLT);
            expect([is.from, is.to]).toEqual(["2026-02-01", "2026-03-31"]);
            expect([is.cfFrom, is.cfTo]).toEqual([DFLT.cfFrom, DFLT.cfTo]);
        });

        it("offers the balance sheet a single date first, labelled as one, and opens on it", () => {
            expect(TAB_CONTROLS.bs.intervals).toEqual(["total", "monthly", "quarterly", "yearly"]);
            expect(TAB_DEFAULTS.bs.interval).toBe("total");
            expect([TAB_CONTROLS.bs.asOf, TAB_CONTROLS.bs.asOfFrom, TAB_CONTROLS.bs.range]).toEqual([true, true, false]);
            expect(TAB_ORDER.filter((tab) => TAB_CONTROLS[tab].asOfFrom)).toEqual(["bs"]);
            expect(intervalLabel("bs", "total")).toBe("Single date");
            expect(intervalLabel("bs", "monthly")).toBe("Monthly");
            expect(intervalLabel("is", "total")).toBe("Total");
        });

        it("offers Total on the ranged reports only, first, and opens the P&L on it", () => {
            expect(TAB_CONTROLS.is.intervals).toEqual(["total", "monthly", "quarterly", "yearly"]);
            expect(TAB_CONTROLS.cf.intervals).toEqual(["total", "monthly", "quarterly", "yearly"]);
            expect(TAB_CONTROLS.nw.intervals).toEqual(["monthly", "quarterly", "yearly"]);
            expect([TAB_DEFAULTS.is.interval, TAB_DEFAULTS.cf.interval, TAB_DEFAULTS.nw.interval]).toEqual(["total", "monthly", "yearly"]);
            // Cash flow traded End + Periods for From/To; net worth kept both.
            expect([TAB_CONTROLS.cf.range, TAB_CONTROLS.cf.end, TAB_CONTROLS.cf.count]).toEqual([true, false, false]);
            expect([TAB_CONTROLS.nw.range, TAB_CONTROLS.nw.end, TAB_CONTROLS.nw.count]).toEqual([false, true, true]);
        });

        it("clamps count and depth to sane ranges", () => {
            const parsed = searchToParams(`tab=cf&count=${MAX_COUNT + 500}&depth=0`, DFLT);
            expect(parsed.count).toBe(MAX_COUNT);
            expect(parsed.depth).toBe(1);
        });
    });
});

describe("UNIT reports/ui/params — the Budget tab's old address", () => {
    it("forwards ?tab=budget, carrying the params the new route still honours", () => {
        // `tab` is dropped (there is no tab to name any more) and from/to/depth
        // survive, so the forwarded link shows the same budget the old one did.
        expect(budgetRedirect("?tab=budget&from=2026-01-01&to=2026-06-30&depth=2")).toBe("?from=2026-01-01&to=2026-06-30&depth=2");
    });

    it("forwards a bare ?tab=budget to no query at all", () => {
        // An empty string, not "?" — appending a lone question mark to the route
        // would put one in the address bar for nothing.
        expect(budgetRedirect("?tab=budget")).toBe("");
    });

    it("declines every URL that is not the budget tab", () => {
        // null, not "": the page distinguishes "forward this" from "forward this
        // with no query", and collapsing them would redirect every reports visit.
        expect(budgetRedirect("?tab=bs&asof=2026-07-08")).toBeNull();
        expect(budgetRedirect("")).toBeNull();
        expect(budgetRedirect("?from=2026-01-01")).toBeNull();
        // A tab that merely CONTAINS the word is not the budget tab.
        expect(budgetRedirect("?tab=budgetary")).toBeNull();
    });

    it("tolerates a missing leading ?", () => {
        expect(budgetRedirect("tab=budget&depth=3")).toBe("?depth=3");
    });
});

describe("UNIT reports/ui/params — the end date shared across tabs", () => {
    const on = (tab: ReportParams["tab"], over: Partial<ReportParams> = {}): ReportParams => ({...DFLT, tab, ...over});

    describe("tabEnd", () => {
        it("reads each tab's own end, and nothing on Subscriptions", () => {
            const p = on("bs", {asOf: "2026-01-01", to: "2026-02-01", cfTo: "2026-03-01", end: "2026-04-01", insEnd: "2026-05-31"});
            expect(tabEnd(p, "bs")).toBe("2026-01-01");
            expect(tabEnd(p, "is")).toBe("2026-02-01");
            expect(tabEnd(p, "cf")).toBe("2026-03-01");
            expect(tabEnd(p, "nw")).toBe("2026-04-01");
            expect(tabEnd(p, "insights")).toBe("2026-05-31");
            expect(tabEnd(p, "subs")).toBeNull();
        });
    });

    describe("alignToEnd", () => {
        it("turns the default P&L into year to date", () => {
            expect(alignToEnd(on("is"), "is", "2026-09-30")).toEqual({from: "2026-01-01", to: "2026-09-30"});
        });

        it("follows the end into another year rather than inverting the range", () => {
            expect(alignToEnd(on("is"), "is", "2025-03-31")).toEqual({from: "2025-01-01", to: "2025-03-31"});
        });

        it("keeps cash flow's trailing twelve months", () => {
            expect(alignToEnd(on("cf"), "cf", "2026-03-31")).toEqual({cfFrom: "2025-04-01", cfTo: "2026-03-31"});
        });

        it("keeps a start the user chose while it is still on or before the new end", () => {
            const fiscal = on("is", {from: "2025-07-01", to: "2026-06-30"});
            expect(alignToEnd(fiscal, "is", "2026-09-30")).toEqual({to: "2026-09-30"});
            expect(alignToEnd(fiscal, "is", "2025-07-01")).toEqual({to: "2025-07-01"});
        });

        it("drops a chosen start that would come after the new end, for the default", () => {
            const chosen = on("cf", {cfFrom: "2026-05-15"});
            expect(alignToEnd(chosen, "cf", "2026-03-31")).toEqual({cfFrom: "2025-04-01", cfTo: "2026-03-31"});
        });

        it("moves only the end on net worth", () => {
            expect(alignToEnd(on("nw"), "nw", "2026-03-31")).toEqual({end: "2026-03-31"});
        });

        it("keeps the balance sheet's multi-period start in step with As of", () => {
            // The default start is the trailing year, and it follows As of.
            expect(alignToEnd(on("bs"), "bs", "2026-03-31")).toEqual({asOf: "2026-03-31", bsFrom: "2025-04-01"});
            // A chosen start stays while it is on or before the new As of, and
            // falls back to the trailing year when it would invert the range.
            const chosen = on("bs", {bsFrom: "2024-01-01"});
            expect(alignToEnd(chosen, "bs", "2026-03-31")).toEqual({asOf: "2026-03-31"});
            expect(alignToEnd(chosen, "bs", "2023-06-30")).toEqual({asOf: "2023-06-30", bsFrom: "2022-07-01"});
        });

        it("re-anchors an Insights preset span on the new end", () => {
            // Default: year over year, 2024-07-01..2026-06-30.
            expect(alignToEnd(on("insights"), "insights", "2026-03-31")).toEqual({insStart: "2024-04-01", insEnd: "2026-03-31"});
            // Quarter over quarter: six months.
            const qoq = on("insights", {insStart: "2026-01-01", insEnd: "2026-06-30"});
            expect(alignToEnd(qoq, "insights", "2026-03-31")).toEqual({insStart: "2025-10-01", insEnd: "2026-03-31"});
        });

        it("changes nothing when the tab already ends there, or has no end", () => {
            expect(alignToEnd(on("bs"), "bs", DFLT.asOf)).toEqual({});
            expect(alignToEnd(on("subs"), "subs", "2026-03-31")).toEqual({});
        });

        it("never leaves a range inverted", () => {
            for (const tab of ["is", "cf", "bs", "insights"] as const) {
                for (const end of ["2020-02-29", "2026-01-01", "2026-07-08", "2031-12-31"]) {
                    const next = {...on(tab), ...alignToEnd(on(tab), tab, end)};
                    const start = tab === "is" ? next.from : tab === "cf" ? next.cfFrom : tab === "bs" ? next.bsFrom : next.insStart;
                    expect(start <= end, `${tab} ${end}`).toBe(true);
                    expect(tabEnd(next, tab)).toBe(end);
                }
            }
        });
    });

    describe("searchNamesEnd", () => {
        it("is true when the URL carries the opening tab's end", () => {
            expect(searchNamesEnd("?tab=bs&asof=2026-03-31")).toBe(true);
            expect(searchNamesEnd("tab=is&from=2026-01-01&to=2026-03-31")).toBe(true);
            expect(searchNamesEnd("?tab=cf&from=2025-04-01&to=2026-03-31")).toBe(true);
            expect(searchNamesEnd("?tab=cf&end=2026-03-31&count=12")).toBe(true); // the legacy form
            expect(searchNamesEnd("?tab=nw&end=2026-03-31")).toBe(true);
            expect(searchNamesEnd("?tab=insights&istart=2024-04-01&iend=2026-03-31")).toBe(true);
        });

        it("is false for another tab's end, a malformed date, no tab, or Subscriptions", () => {
            expect(searchNamesEnd("?tab=bs&to=2026-03-31")).toBe(false);
            expect(searchNamesEnd("?tab=bs&asof=yesterday")).toBe(false);
            expect(searchNamesEnd("?asof=2026-03-31")).toBe(false);
            expect(searchNamesEnd("?tab=subs")).toBe(false);
            expect(searchNamesEnd("")).toBe(false);
        });
    });
});

describe("UNIT hledger.conf depth defaults", () => {
    const none = {all: null, perRegex: []};
    const effective = {balancesheet: {all: 1, perRegex: []}, incomestatement: none, cashflow: {all: 4, perRegex: []}, balance: {all: 0, perRegex: []}};

    it("seeds Cash Flow from [cashflow], and Net Worth and Accounts from [balance], clamped to the control", () => {
        expect(confDepthDefault("cf", effective)).toBe(4);
        expect(confDepthDefault("nw", effective)).toBe(1);
        expect(confDepthDefault("accounts", {...effective, balance: {all: 2, perRegex: []}})).toBe(2);
        expect(confDepthDefault("cf", {...effective, cashflow: none})).toBeNull();
    });

    it("leaves the tabs with no depth control alone", () => {
        for (const tab of ["bs", "is", "insights", "subs"] as const) expect(confDepthDefault(tab, effective)).toBeNull();
        expect(confDepthDefault("cf", null)).toBeNull();
    });

    it("seeds the P&L's depth from [incomestatement], clamped, or not at all", () => {
        expect(confIsDepth(effective)).toBeNull();
        expect(confIsDepth({...effective, incomestatement: {all: 2, perRegex: []}})).toBe(2);
        expect(confIsDepth({...effective, incomestatement: {all: 0, perRegex: []}})).toBe(1);
        expect(confIsDepth(null)).toBeNull();
    });

    it("knows when a URL names its own depth", () => {
        expect(searchNamesDepth("?tab=cf&depth=2")).toBe(true);
        expect(searchNamesDepth("tab=cf")).toBe(false);
    });
});

describe("UNIT reports/ui/params — the Accounts tab (2026-10-28)", () => {
    const now = "2026-10-28";
    const dflt = defaultReportParams(now);

    it("is a tab after Net Worth, with cash flow's range-and-grain controls and a depth, plus daily and weekly", () => {
        expect(TAB_ORDER).toEqual(["insights", "bs", "is", "cf", "nw", "accounts", "subs", "custom"]);
        expect(TAB_LABELS.accounts).toBe("Accounts");
        expect({...TAB_CONTROLS.accounts, intervals: []}).toEqual({...TAB_CONTROLS.cf, intervals: []});
        expect(TAB_CONTROLS.accounts.intervals).toEqual(["total", "daily", "weekly", "monthly", "quarterly", "yearly"]);
    });

    it("shares cash flow's range, so switching between the two keeps it", () => {
        expect(rangeKeys("accounts")).toEqual(rangeKeys("cf"));
        const params = {...dflt, tab: "accounts" as const, cfFrom: "2026-01-01", cfTo: "2026-06-30", interval: "quarterly" as const, depth: 2, empty: true};
        const search = paramsToSearch(params);
        expect(search).toContain("from=2026-01-01");
        expect(search).toContain("empty=1");
        expect(searchToParams(search, dflt)).toEqual(params);
    });

    it("reads an old `commodity=X` link as only X, and `commodity=X&as=Y` as only X shown in Y", () => {
        expect(searchToParams("tab=accounts&commodity=AAPL", dflt).commodities.accounts).toEqual({showIn: null, atCost: false, only: ["AAPL"]});
        expect(searchToParams("tab=accounts&commodity=AAPL&as=%24", dflt).commodities.accounts).toEqual({showIn: "$", atCost: false, only: ["AAPL"]});
        // The bare-number commodity, which an old link spelled `commodity=`.
        expect(searchToParams("tab=accounts&commodity=", dflt).commodities.accounts).toEqual({showIn: null, atCost: false, only: [""]});
        // `as` meant nothing without a commodity, and still means nothing.
        expect(searchToParams("tab=accounts&as=%24", dflt).commodities.accounts).toBeNull();
        // And the link is rewritten in the new spelling.
        expect(paramsToSearch(searchToParams("tab=accounts&commodity=AAPL&as=%24", dflt))).toContain("in=%24&only=AAPL");
        expect(paramsToSearch(searchToParams("tab=accounts&commodity=AAPL&as=%24", dflt))).not.toContain("commodity=");
    });

    it("writes `empty` only on its own tab", () => {
        expect(paramsToSearch({...dflt, tab: "cf", empty: true})).not.toContain("empty");
        expect(searchToParams("tab=cf&empty=1", dflt).empty).toBe(false);
    });
});

describe("UNIT reports/ui/params — the Commodities choice in the URL", () => {
    const dflt = defaultReportParams("2026-07-08");
    const with_ = (tab: CommodityTab, choice: CommodityChoice): ReportParams => ({...dflt, tab, commodities: {...dflt.commodities, [tab]: choice}});

    it("is offered on the balance sheet, the P&L, cash flow, net worth, Accounts, Insights and Subscriptions", () => {
        expect(COMMODITY_TABS).toEqual(["bs", "is", "cf", "nw", "accounts", "insights", "subs"]);
        expect(TAB_ORDER.filter(hasCommodityChoice)).toEqual(["insights", "bs", "is", "cf", "nw", "accounts", "subs"]);
    });

    it("calls net worth's unconverted choice Market value", () => {
        expect(unconvertedLabel("nw")).toBe("Market value");
        for (const tab of COMMODITY_TABS.filter((t) => t !== "nw")) expect(unconvertedLabel(tab)).toBe("As recorded");
        const atCost = {...dflt, tab: "nw" as const, commodities: {...dflt.commodities, nw: {showIn: null, atCost: true, except: []}}};
        expect(controlsSummary(atCost, {present: ["$", "€"], showIn: ["$"], hasCosts: true})).toContain("At cost");
        const narrowed = {...dflt, tab: "nw" as const, commodities: {...dflt.commodities, nw: {showIn: null, atCost: false, except: ["€"]}}};
        expect(controlsSummary(narrowed, {present: ["$", "€"], showIn: ["$"], hasCosts: false})).toContain("Market value · 1 hidden");
    });

    it.each<[string, CommodityChoice, string]>([
        ["shown in ₹", {showIn: "₹", atCost: false, except: []}, "in=%E2%82%B9"],
        ["at cost in €", {showIn: "€", atCost: true, except: []}, "in=%E2%82%AC&cost=1"],
        ["at cost, unconverted", {showIn: null, atCost: true, except: []}, "cost=1"],
        ["without points and tokens", {showIn: null, atCost: false, except: ["TOK", "POINTS"]}, "except=POINTS%2CTOK"],
        ["only dollars and euros", {showIn: "₹", atCost: false, only: ["€", "$"]}, "in=%E2%82%B9&only=%24%2C%E2%82%AC"],
        ["only bare numbers", {showIn: null, atCost: false, only: [""]}, "only="],
    ])("round-trips a choice %s on every tab that has one", (_name, choice, written) => {
        for (const tab of COMMODITY_TABS) {
            const params = with_(tab, choice);
            const search = paramsToSearch(params);
            expect(search).toContain(written);
            const back = searchToParams(search, dflt);
            expect(back.commodities[tab]).toEqual({...choice, ...("only" in choice ? {only: [...choice.only].sort()} : {except: [...choice.except].sort()})});
            expect(back.tab).toBe(tab);
        }
    });

    it("writes nothing while nothing is chosen, so a plain link is the one it always was", () => {
        for (const tab of COMMODITY_TABS) {
            const search = paramsToSearch({...dflt, tab});
            for (const name of ["in=", "cost=", "only=", "except=", "show="]) expect(search).not.toContain(name);
            expect(searchToParams(search, dflt).commodities).toEqual(dflt.commodities);
        }
    });

    it("says As recorded out loud on a tab that opens in the main money, and only there", () => {
        for (const tab of COMMODITY_TABS) {
            const opens = (MAIN_MONEY_VIEWS as readonly string[]).includes(tab);
            const search = paramsToSearch(with_(tab, AS_RECORDED));
            expect(search.includes("show=recorded")).toBe(opens);
            expect(searchToParams(search, dflt).commodities[tab]).toEqual(AS_RECORDED);
        }
        const rupees: CommodityChoice = {showIn: "₹", atCost: false, except: []};
        const base = {...dflt, commodities: {...dflt.commodities, bs: rupees}};
        expect(searchToParams("tab=bs&show=recorded", base).commodities.bs, "a link's As recorded wins over what is remembered").toEqual(AS_RECORDED);
        expect(searchToParams("tab=bs&show=nonsense", base).commodities.bs).toEqual(rupees);
        expect(searchToParams("tab=nw&show=recorded", dflt).commodities.nw, "nothing there to tell apart").toEqual(AS_RECORDED);
    });

    it("opens the statements, Accounts and Insights in the main money, and leaves the rest as they were", () => {
        const unchosen = Object.entries(unchosenChoices()).filter(([, choice]) => choice === null);
        expect(unchosen.map(([view]) => view).sort()).toEqual(["accounts", "bs", "cf", "insights", "is"]);
    });

    it("names a choice in the folded summary, As recorded too, but never one nobody made", () => {
        const offer = {present: ["$", "€"], showIn: ["$"], hasCosts: false};
        expect(controlsSummary({...dflt, tab: "bs"}, offer)).not.toContain("recorded");
        expect(controlsSummary({...dflt, tab: "bs"}, offer)).not.toContain("$");
        expect(controlsSummary(with_("bs", AS_RECORDED), offer)).toContain("As recorded");
        expect(controlsSummary(with_("subs", AS_RECORDED), offer)).not.toContain("As recorded");
    });

    it("a link that states no choice keeps the remembered one; one that states any part replaces it whole", () => {
        const remembered: CommodityChoice = {showIn: "₹", atCost: true, except: ["POINTS"]};
        const base = {...dflt, commodities: {...unchosenChoices(), bs: remembered}};
        expect(searchToParams("tab=bs&asof=2026-06-30", base).commodities.bs).toEqual(remembered);
        expect(searchToParams("tab=bs&asof=2026-06-30&in=%24", base).commodities.bs).toEqual({showIn: "$", atCost: false, except: []});
    });

    it("states only the active tab's choice: the others keep theirs", () => {
        const remembered: CommodityChoice = {showIn: "€", atCost: false, except: []};
        const base = {...dflt, commodities: {...unchosenChoices(), is: remembered}};
        const parsed = searchToParams("tab=bs&in=%E2%82%B9", base);
        expect(parsed.commodities.bs?.showIn).toBe("₹");
        expect(parsed.commodities.is).toEqual(remembered);
        // The P&L's choice is not written on the balance sheet's link.
        expect(paramsToSearch({...parsed, tab: "bs"})).not.toContain("%E2%82%AC");
    });

    it("Insights has the control too: its link carries its own choice, never another tab's", () => {
        const params = {...dflt, tab: "insights" as const, commodities: {...dflt.commodities, bs: {showIn: "₹", atCost: true, except: []} as CommodityChoice}};
        expect(paramsToSearch(params)).not.toContain("in=");
        expect(searchToParams("tab=insights&in=%E2%82%B9&cost=1", dflt).commodities).toEqual({
            ...dflt.commodities,
            insights: {showIn: "₹", atCost: true, except: []},
        });
    });

    it("reads only over except when a link has both, and an empty only as no narrowing", () => {
        const q = (search: string) => searchCommodityChoice(new URLSearchParams(search));
        expect(q("only=%24&except=TOK")).toEqual({showIn: null, atCost: false, only: ["$"]});
        expect(q("cost=0")).toEqual(AS_RECORDED);
        expect(q("tab=bs")).toBeNull();
    });

    it('round-trips Show in bare numbers, the commodity `""`, as `in=`', () => {
        const bare: CommodityChoice = {showIn: "", atCost: false, only: [""]};
        const q = new URLSearchParams();
        commodityChoiceToSearch(bare, q);
        expect(q.toString()).toBe("in=&only=");
        expect(searchCommodityChoice(q)).toEqual(bare);
    });

    it("writes into a URLSearchParams the page already holds", () => {
        const q = new URLSearchParams("tab=is");
        commodityChoiceToSearch({showIn: "$", atCost: false, except: ["TOK"]}, q);
        expect(q.toString()).toBe("tab=is&in=%24&except=TOK");
    });
});

describe("UNIT reports/ui/params — following the remembered choices", () => {
    const euros: CommodityChoice = {showIn: "EUR", atCost: false, except: []};
    const rupees: CommodityChoice = {showIn: "₹", atCost: false, except: []};

    it("a reconnect reading the same choices again changes nothing, a link's choice included", () => {
        const before = unchosenChoices();
        const shown = {...before, bs: euros};
        expect(followRememberedChoices(shown, before, unchosenChoices())).toBe(shown);
    });

    it("a view whose remembered choice changed takes it; the others keep what they show", () => {
        const before = unchosenChoices();
        const shown = {...before, bs: euros};
        const next = followRememberedChoices(shown, before, {...before, is: rupees});
        expect(next.is).toEqual(rupees);
        expect(next.bs).toEqual(euros);
    });

    it("another book's choice for the link's tab replaces the link's", () => {
        const before = unchosenChoices();
        const next = followRememberedChoices({...before, bs: euros}, before, {...before, bs: rupees});
        expect(next.bs).toEqual(rupees);
    });
});

describe("UNIT reports/ui/params — the folded controls' summary", () => {
    const at = (tab: ReportTab, patch: Partial<ReportParams> = {}): string => controlsSummary({...defaultReportParams("2026-07-08"), tab, ...patch});

    it.each<[ReportTab, Partial<ReportParams>, string]>([
        ["bs", {interval: "total", asOf: "2026-07-08"}, "as of 2026-07-08 · Single date"],
        ["bs", {interval: "monthly", bsFrom: "2025-08-01", asOf: "2026-07-08"}, "2025-08-01 – 2026-07-08 · Monthly"],
        ["is", {interval: "total", from: "2026-01-01", to: "2026-07-08"}, "2026-01-01 – 2026-07-08 · Total · all depths"],
        ["is", {interval: "total", from: "2026-01-01", to: "2026-07-08", isDepth: 2, depth: 5}, "2026-01-01 – 2026-07-08 · Total · depth 2"],
        ["is", {interval: "monthly", from: "2026-01-01", to: "2026-07-08", isBudget: true}, "2026-01-01 – 2026-07-08 · Monthly · all depths · budget"],
        ["cf", {interval: "monthly", cfFrom: "2025-08-01", cfTo: "2026-07-08", depth: 2}, "2025-08-01 – 2026-07-08 · Monthly · depth 2"],
        ["nw", {interval: "yearly", count: 5, end: "2026-07-08", depth: 3}, "5 × yearly to 2026-07-08 · depth 3"],
        ["insights", {}, ""],
        ["subs", {}, ""],
    ])("%s %j reads %j", (tab, patch, summary) => {
        expect(at(tab, patch)).toBe(summary);
    });

    it("adds the Commodities choice when the control shows and is not As recorded", () => {
        const offered = {present: ["₹", "$", "POINTS"], showIn: ["₹", "$"], hasCosts: true};
        const params = {...defaultReportParams("2026-07-08"), tab: "bs" as const, interval: "total" as const};
        const chosen = {...params, commodities: {...params.commodities, bs: {showIn: "₹", atCost: true, except: ["POINTS"]} as CommodityChoice}};
        expect(controlsSummary(chosen, offered)).toBe("as of 2026-07-08 · Single date · In ₹ · at cost · 1 hidden");
        // As recorded is the plain reading, and says nothing.
        expect(controlsSummary(params, offered)).toBe("as of 2026-07-08 · Single date");
        // No control (one commodity, or no block): nothing to summarise.
        expect(controlsSummary(chosen, {present: ["₹"], showIn: [], hasCosts: false})).toBe("as of 2026-07-08 · Single date");
        expect(controlsSummary(chosen)).toBe("as of 2026-07-08 · Single date");
    });
});

describe("UNIT reports/ui/params — the P&L's Depth slider", () => {
    const dflt = defaultReportParams("2026-07-08");

    it("shows unlimited at the max, and a set depth as itself (capped at the max)", () => {
        expect(isDepthShown({...dflt, isDepth: null}, 4)).toBe(4);
        expect(isDepthShown({...dflt, isDepth: 2}, 4)).toBe(2);
        expect(isDepthShown({...dflt, isDepth: 9}, 4)).toBe(4);
        expect(isDepthShown({...dflt, isDepth: null}, 0)).toBe(1);
    });

    it("stores the max as unlimited, so a deeper journal still shows every account", () => {
        expect(isDepthFromSlider(4, 4)).toBeNull();
        expect(isDepthFromSlider(3, 4)).toBe(3);
        expect(isDepthFromSlider(1, 4)).toBe(1);
    });
});
