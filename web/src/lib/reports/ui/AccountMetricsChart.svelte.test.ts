// The Accounts report's commodity picker and chart, mounted over a literal
// report. Structure only (jsdom draws into a 0×0 box): whether the chart is
// there, its heading and legend, and the picker's options.

import {fireEvent, render} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import {dec, type MixedAmount} from "#lib/domain/money.js";
import {periodsOf} from "#lib/reports/test-helpers.js";
import type {AccountReport, AccountReportRow} from "#lib/reports/types.js";
import {restrictAccountReport} from "./accountMetrics";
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
    commodities: [],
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

function mountChart(commodity: string | null, report: AccountReport = REPORT) {
    return render(AccountMetricsChart, {
        props: {report: restrictAccountReport(report, commodity, false), commodity, interval: "monthly", styles: new Map(), collapsed: new Set<string>()},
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

describe("COMPONENT reports/ui/AccountReportControls — the commodity picker", () => {
    const options = (): string[] => [...document.querySelectorAll('[data-testid="accounts-commodity"] option')].map((o) => o.textContent?.trim() ?? "");

    it("offers All and every commodity in the report when the caller binds one", () => {
        render(AccountReportControls, {props: {report: REPORT, selected: new Set<string>(), empty: false, commodity: null}});
        expect(options()).toEqual(["All commodities", "line", "commit"]);
    });

    it("keeps a chosen commodity the report lacks, so it can be moved off", () => {
        render(AccountReportControls, {props: {report: REPORT, selected: new Set<string>(), empty: false, commodity: "km"}});
        expect(options()).toEqual(["All commodities", "line", "commit", "km"]);
    });

    it("offers no picker when the caller does not bind one (Projections)", () => {
        const {queryByTestId} = render(AccountReportControls, {props: {report: REPORT, selected: new Set<string>(), empty: false}});
        expect(queryByTestId("accounts-commodity")).toBeNull();
    });
});

describe("COMPONENT reports/ui/AccountReportControls — Show as", () => {
    // The engine's list: AAPL priced in $ (and EUR through $), MSFT in EUR only, lines in nothing.
    const PRICED: AccountReport = {
        ...REPORT,
        commodities: [
            {commodity: "AAPL", valueTargets: ["$", "EUR"]},
            {commodity: "MSFT", valueTargets: ["EUR"]},
            {commodity: "line", valueTargets: []},
        ],
    };
    const props = (commodity: string | null, showAs: string | null) => ({report: PRICED, selected: new Set<string>(), empty: false, commodity, showAs});
    const showAs = (): HTMLSelectElement | null => document.querySelector('[data-testid="accounts-show-as"]');

    it("lists the engine's commodities, and what a chosen one can be shown as", () => {
        render(AccountReportControls, {props: props("AAPL", null)});
        const commodities = [...document.querySelectorAll('[data-testid="accounts-commodity"] option')].map((o) => o.textContent?.trim());
        expect(commodities).toEqual(["All commodities", "AAPL", "MSFT", "line"]);
        expect([...showAs()!.options].map((o) => o.textContent?.trim())).toEqual(["AAPL", "$", "EUR"]);
    });

    it("is not offered for All, or for a commodity nothing prices", () => {
        render(AccountReportControls, {props: props(null, null)});
        expect(showAs()).toBeNull();
        document.body.innerHTML = "";
        render(AccountReportControls, {props: props("line", null)});
        expect(showAs()).toBeNull();
    });

    it("lets go of a Show as the newly picked commodity cannot be shown as", async () => {
        render(AccountReportControls, {props: props("AAPL", "$")});
        expect(showAs()!.selectedOptions[0]!.textContent?.trim()).toBe("$");
        const picker = document.querySelector<HTMLSelectElement>('[data-testid="accounts-commodity"]')!;
        picker.value = [...picker.options].find((o) => o.textContent?.trim() === "MSFT")!.value;
        await fireEvent.change(picker);
        // MSFT has no $ price: back to MSFT as itself, and $ is no longer listed.
        expect(showAs()!.selectedOptions[0]!.textContent?.trim()).toBe("MSFT");
        expect([...showAs()!.options].map((o) => o.textContent?.trim())).toEqual(["MSFT", "EUR"]);
    });
});
