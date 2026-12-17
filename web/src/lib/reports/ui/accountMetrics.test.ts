// The Accounts report in one commodity: the picker's list, the narrowing of
// every cell, row and total, and the chart's lines (which rows, which reading,
// the cap).

import {describe, expect, it} from "vitest";
import {dec, type MixedAmount} from "#lib/domain/money.js";
import {periodsOf} from "#lib/reports/test-helpers.js";
import type {AccountReport, AccountReportRow, AccountReportSection} from "#lib/reports/types.js";
import {accountsFixture} from "#lib/testing/projectionFixture.js";
import {
    accountCharts,
    axisUnit,
    chartNote,
    chartReading,
    chartShown,
    cumulativeChart,
    reportCommodities,
    restrictAccountReport,
    runningTotals,
    shortAccountNames,
} from "./accountMetrics";

/** A mixed amount from `[commodity, whole units]` pairs. */
const mixed = (...pairs: [string, number][]): MixedAmount => new Map(pairs.map(([c, n]) => [c, dec(n, 0)]));

const row = (account: string, values: MixedAmount[], summary: MixedAmount): AccountReportRow => ({
    account,
    depth: account.split(":").length,
    values,
    summary,
});

const BUCKETS = ["2026-01", "2026-02", "2026-03"];

/** A repo journal's untyped counters: commits and lines under one parent, stars on their own. */
function counters(): AccountReport {
    const other: AccountReportSection = {
        section: "other",
        reading: "change",
        rows: [
            row("gh", [mixed(["commit", 10], ["line", 500]), mixed(["commit", 4]), mixed(["star", 2])], mixed(["commit", 14], ["line", 500], ["star", 2])),
            row("gh:commits", [mixed(["commit", 10]), mixed(["commit", 4]), new Map()], mixed(["commit", 14])),
            row("gh:loc", [mixed(["line", 500]), new Map(), new Map()], mixed(["line", 500])),
            row("gh:stars", [new Map(), new Map(), mixed(["star", 2])], mixed(["star", 2])),
        ],
        totals: [mixed(["commit", 10], ["line", 500]), mixed(["commit", 4]), mixed(["star", 2])],
        summary: mixed(["commit", 14], ["line", 500], ["star", 2]),
    };
    return {kind: "accounts", buckets: BUCKETS, periods: periodsOf(BUCKETS), sections: [other], commodities: []};
}

describe("UNIT reports/ui/accountMetrics — the commodity list", () => {
    it("lists every commodity in the report, most-used first, ties alphabetical", () => {
        expect(reportCommodities(counters())).toEqual(["commit", "line", "star"]);
    });

    it("is empty for an empty report", () => {
        expect(reportCommodities({...counters(), sections: []})).toEqual([]);
    });
});

describe("UNIT reports/ui/accountMetrics — narrowing to one commodity", () => {
    it("is the report itself for All", () => {
        const report = counters();
        expect(restrictAccountReport(report, null, false)).toBe(report);
    });

    it("keeps only that commodity in every cell, row summary, total and section summary", () => {
        const [section] = restrictAccountReport(counters(), "commit", false).sections;
        expect(section!.rows.map((r) => r.account)).toEqual(["gh", "gh:commits"]);
        expect(section!.rows[0]!.values).toEqual([mixed(["commit", 10]), mixed(["commit", 4]), new Map()]);
        expect(section!.rows[0]!.summary).toEqual(mixed(["commit", 14]));
        expect(section!.totals).toEqual([mixed(["commit", 10]), mixed(["commit", 4]), new Map()]);
        expect(section!.summary).toEqual(mixed(["commit", 14]));
    });

    it("keeps the rows with nothing in it when empty accounts are shown", () => {
        const [section] = restrictAccountReport(counters(), "commit", true).sections;
        expect(section!.rows.map((r) => r.account)).toEqual(["gh", "gh:commits", "gh:loc", "gh:stars"]);
        expect(section!.rows[2]!.values.every((v) => v.size === 0)).toBe(true);
    });

    it("drops a section left with no rows, unless empty accounts are shown", () => {
        expect(restrictAccountReport(counters(), "EUR", false).sections).toEqual([]);
        expect(restrictAccountReport(counters(), "EUR", true).sections).toHaveLength(1);
    });

    it("works for money too: $ only, its all-zero row gone", () => {
        const narrowed = restrictAccountReport(accountsFixture(), "$", false);
        expect(narrowed.sections.map((s) => s.rows.map((r) => r.account))).toEqual([
            ["assets", "assets:checking"],
            ["income", "income:salary"],
            ["expenses", "expenses:rent"],
        ]);
        expect(narrowed.sections[2]!.summary).toEqual(accountsFixture().sections[2]!.summary);
    });
});

describe("UNIT reports/ui/accountMetrics — the chart", () => {
    it("draws one line per displayed leaf, never a parent beside its children, labelled by what differs", () => {
        const report = restrictAccountReport(counters(), "commit", false);
        // `gh` folds into its only remaining child, `gh:commits`: one line.
        const [chart] = accountCharts(report, "commit", new Set());
        expect(chart!.reading).toBe("change");
        expect(chart!.series).toEqual([{name: "gh:commits", values: [10, 4, 0]}]);
        expect(chart!.available).toBe(1);
    });

    it("draws a collapsed parent as one line", () => {
        const report = restrictAccountReport(counters(), "commit", true);
        const [open] = accountCharts(report, "commit", new Set());
        // The empty `loc` and `stars` rows stay in the table but draw nothing;
        // a lone line keeps its full name.
        expect(open!.series.map((s) => s.name)).toEqual(["gh:commits"]);
        const [shut] = accountCharts(report, "commit", new Set(["gh"]));
        expect(shut!.series).toEqual([{name: "gh", values: [10, 4, 0]}]);
    });

    it("leaves out rows with nothing to draw, even when they are shown in the table", () => {
        const report = restrictAccountReport(counters(), "line", true);
        expect(accountCharts(report, "line", new Set())[0]!.series.map((s) => s.name)).toEqual(["gh:loc"]);
    });

    it("draws balances and changes as separate charts, each the table's own cells", () => {
        const report = accountsFixture();
        const charts = accountCharts(report, "$", new Set());
        expect(charts.map((c) => c.reading)).toEqual(["balance", "change"]);
        // The balance chart plots closing balances, as the table does.
        expect(charts[0]!.series).toEqual([{name: "assets:checking", values: [10800, 11600, 12400, 13200]}]);
        // Revenue and expenses read as changes; their leaves share one chart,
        // natural signs as in the table. The all-zero shopping row draws nothing.
        expect(charts[1]!.series).toEqual([
            {name: "income:salary", values: [-5000, -5000, -5000, -5000]},
            {name: "expenses:rent", values: [4200, 4200, 4200, 4200]},
        ]);
    });

    it("keeps only the largest lines past the cap, in table order, and counts the rest", () => {
        const sizes = [5, 50, 1, 40, 30];
        const accounts = sizes.map((_, i) => `m:a${i}`);
        const section: AccountReportSection = {
            section: "other",
            reading: "change",
            rows: [
                row(
                    "m",
                    BUCKETS.map(() => mixed(["km", 1])),
                    mixed(["km", 3])
                ),
                ...accounts.map((account, i) =>
                    row(
                        account,
                        BUCKETS.map(() => mixed(["km", sizes[i]!])),
                        mixed(["km", sizes[i]! * 3])
                    )
                ),
            ],
            totals: [],
            summary: new Map(),
        };
        const report: AccountReport = {kind: "accounts", buckets: BUCKETS, periods: periodsOf(BUCKETS), sections: [section], commodities: []};
        const [chart] = accountCharts(report, "km", new Set(), 3);
        expect(chart!.series.map((s) => s.name)).toEqual(["a1", "a3", "a4"]);
        expect(chart!.available).toBe(5);
    });

    it("ranks by size, so a large negative line is kept over a small positive one", () => {
        const section: AccountReportSection = {
            section: "revenue",
            reading: "change",
            rows: [row("r", [mixed(["$", -100])], mixed(["$", -100])), row("s", [mixed(["$", 10])], mixed(["$", 10]))],
            totals: [],
            summary: new Map(),
        };
        const report: AccountReport = {kind: "accounts", buckets: ["2026"], periods: periodsOf(["2026"]), sections: [section], commodities: []};
        expect(accountCharts(report, "$", new Set(), 1)[0]!.series.map((s) => s.name)).toEqual(["r"]);
    });
});

describe("UNIT reports/ui/accountMetrics — words and gates", () => {
    it("names a chart's points by the section's reading and the interval", () => {
        expect(chartReading("change", "monthly")).toBe("change per month");
        expect(chartReading("balance", "quarterly")).toBe("balance at end of quarter");
        expect(chartReading("change", "total")).toBe("change per period");
        expect(chartReading("change", "monthly", true)).toBe("running total by month");
        expect(chartReading("balance", "monthly", true)).toBe("balance at end of month");
    });

    it("notes how many accounts a chart draws, the cap, or a lone line's account (it has no legend)", () => {
        const line = (name: string) => ({name, values: [1]});
        expect(chartNote({reading: "change", series: [line("gh:stars")], available: 1})).toBe("gh:stars");
        expect(chartNote({reading: "change", series: [line("a"), line("b")], available: 2})).toBe("2 accounts");
        expect(chartNote({reading: "change", series: [line("a"), line("b")], available: 7})).toBe("showing the 2 largest of 7 accounts");
    });

    it("is shown only for one commodity over more than one period", () => {
        expect(chartShown("line", counters())).toBe(true);
        expect(chartShown(null, counters())).toBe(false);
        const one: AccountReport = {...counters(), buckets: ["2026"], periods: periodsOf(["2026"])};
        expect(chartShown("line", one)).toBe(false);
    });

    it("drops the shared leading segments, always keeping the last", () => {
        expect(shortAccountNames(["gh:z:l:commits", "gh:z:l:loc:added"])).toEqual(["commits", "loc:added"]);
        expect(shortAccountNames(["a:b", "a:b:c"])).toEqual(["b", "b:c"]);
        expect(shortAccountNames(["only:one"])).toEqual(["only:one"]);
    });

    it("keeps a symbol on the axis and leaves a word unit to the heading", () => {
        expect(axisUnit("$")).toBe("$");
        expect(axisUnit("€")).toBe("€");
        expect(axisUnit("line")).toBe("");
        expect(axisUnit("EUR")).toBe("");
        expect(axisUnit("")).toBe("");
    });

    it("sums a change line as it goes, leaving gaps as gaps and balance charts alone", () => {
        expect(runningTotals([3, -1, null, 5])).toEqual([3, 2, null, 7]);
        const series = [{name: "stars", values: [1, 2, 0]}];
        expect(cumulativeChart({reading: "change", series, available: 1}).series[0]!.values).toEqual([1, 3, 3]);
        expect(cumulativeChart({reading: "balance", series, available: 1}).series[0]!.values).toEqual([1, 2, 0]);
    });
});
