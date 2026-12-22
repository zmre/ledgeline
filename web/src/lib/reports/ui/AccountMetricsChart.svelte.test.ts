// The Accounts report's chart and its own controls, mounted over a literal
// report. Structure only (jsdom draws into a 0×0 box): whether the chart is
// there, its heading and legend.

import {fireEvent, render} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import {dec, type MixedAmount} from "#lib/domain/money.js";
import {accountsInOnly, periodsOf} from "#lib/reports/test-helpers.js";
import type {AccountReport, AccountReportRow} from "#lib/reports/types.js";
import AccountMetricsChart from "./AccountMetricsChart.svelte";
import AccountReportControls from "./AccountReportControls.svelte";

const mixed = (...pairs: [string, number][]): MixedAmount => new Map(pairs.map(([c, n]) => [c, dec(n, 0)]));
const row = (account: string, values: MixedAmount[]): AccountReportRow => ({
    account,
    depth: account.split(":").length,
    values,
    summary: values.reduce((sum, v) => {
        const out = new Map(sum);
        for (const [c, q] of v) out.set(c, dec((out.get(c)?.m ?? 0n) + q.m, 0));
        return out;
    }, new Map()),
});

const BUCKETS = ["2026-01", "2026-02", "2026-03"];
const REPORT: AccountReport = {
    kind: "accounts",
    buckets: BUCKETS,
    periods: periodsOf(BUCKETS),
    sections: [
        {
            section: "other",
            reading: "change",
            rows: [
                row("gh", [mixed(["commit", 10], ["line", 500]), mixed(["commit", 4], ["line", 90]), mixed(["line", 20])]),
                row("gh:commits", [mixed(["commit", 10]), mixed(["commit", 4]), new Map()]),
                row("gh:loc", [mixed(["line", 300]), mixed(["line", 90]), new Map()]),
                row("gh:tests", [mixed(["line", 200]), new Map(), mixed(["line", 20])]),
            ],
            totals: [mixed(["commit", 10], ["line", 500]), mixed(["commit", 4], ["line", 90]), mixed(["line", 20])],
            summary: mixed(["commit", 14], ["line", 610]),
        },
    ],
};

/** The chart over `report` as the engine narrows it to `commodity` ("only"); null is the whole report. */
function mountChart(commodity: string | null, report: AccountReport = REPORT) {
    return render(AccountMetricsChart, {
        props: {
            report: commodity === null ? report : accountsInOnly(report, commodity),
            commodity,
            interval: "monthly",
            styles: new Map(),
            collapsed: new Set<string>(),
        },
    });
}

const legend = (): string[] =>
    [...document.querySelectorAll('[data-testid="account-metrics-chart-change-legend"] li')].map((li) => li.textContent?.trim() ?? "");

describe("COMPONENT reports/ui/AccountMetricsChart", () => {
    it("draws the chart for one commodity, one legend entry per displayed account, headed by what the points are", () => {
        const {getByTestId} = mountChart("line");
        const chart = getByTestId("account-metrics-chart");
        expect(chart.textContent).toContain("line: change per month");
        expect(chart.textContent).toContain("2 accounts");
        expect(legend()).toEqual(["loc", "tests"]);
    });

    it("turns the change chart into running totals with its toggle", async () => {
        const {getByTestId} = mountChart("line");
        const chart = getByTestId("account-metrics-chart");
        await fireEvent.click(getByTestId("account-metrics-running"));
        expect(chart.textContent).toContain("line: running total by month");
        expect(legend()).toEqual(["loc", "tests"]);
    });

    it("draws nothing for All commodities", () => {
        const {queryByTestId} = mountChart(null);
        expect(queryByTestId("account-metrics-chart")).toBeNull();
    });

    it("draws nothing over a single period", () => {
        const one: AccountReport = {
            ...REPORT,
            buckets: ["2026"],
            periods: periodsOf(["2026"]),
            sections: REPORT.sections.map((s) => ({...s, rows: s.rows.map((r) => ({...r, values: r.values.slice(0, 1)})), totals: s.totals.slice(0, 1)})),
        };
        const {queryByTestId} = mountChart("line", one);
        expect(queryByTestId("account-metrics-chart")).toBeNull();
    });
});

describe("COMPONENT reports/ui/AccountReportControls", () => {
    it("offers the accounts and empty rows, and leaves commodities to the Commodities control", () => {
        const {getByTestId, queryByTestId} = render(AccountReportControls, {props: {report: REPORT, selected: new Set<string>(), empty: false}});
        expect(getByTestId("accounts-empty")).toBeTruthy();
        expect(queryByTestId("accounts-commodity")).toBeNull();
        expect(queryByTestId("accounts-show-as")).toBeNull();
    });
});
