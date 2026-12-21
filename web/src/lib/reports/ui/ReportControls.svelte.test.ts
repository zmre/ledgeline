// The report controls bar, mounted per tab: which controls each tab
// shows, which Interval options it offers, and which params its From/To edit.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {AS_RECORDED} from "#lib/components/commodityChoice.js";
import type {ReportCommodities} from "#lib/reports/types.js";
import {defaultReportParams, type ReportParams, type ReportTab} from "./params";
import ReportControls from "./ReportControls.svelte";

const mount = (tab: ReportTab, patch: Partial<ReportParams> = {}) => {
    const params: ReportParams = {...defaultReportParams("2026-07-08"), tab, ...patch};
    render(ReportControls, {params, maxDepth: 4});
    return params;
};

/** The Interval select's options, as labelled. */
const intervalOptions = (): string[] => [...screen.getByLabelText<HTMLSelectElement>("Interval").options].map((option) => option.textContent?.trim() ?? "");

describe("COMPONENT ReportControls", () => {
    it("gives the P&L From, To and an Interval that offers Total first", () => {
        mount("is", {interval: "total"});
        expect(screen.getByLabelText("From")).toBeDefined();
        expect(screen.getByLabelText("To")).toBeDefined();
        expect(intervalOptions()).toEqual(["Total", "Monthly", "Quarterly", "Yearly"]);
        expect(screen.getByLabelText<HTMLSelectElement>("Interval").value).toBe("total");
        expect(screen.queryByLabelText("Number of periods")).toBeNull();
    });

    it("gives cash flow From/To over its OWN range, an Interval with Total, and no End or Periods", () => {
        mount("cf");
        expect(screen.getByLabelText<HTMLInputElement>("From").value).toBe("2025-08-01");
        expect(screen.getByLabelText<HTMLInputElement>("To").value).toBe("2026-07-08");
        expect(intervalOptions()).toEqual(["Total", "Monthly", "Quarterly", "Yearly"]);
        expect(screen.queryByLabelText("End")).toBeNull();
        expect(screen.queryByLabelText("Number of periods")).toBeNull();
    });

    it("writes cash flow's dates to cfFrom/cfTo, leaving the P&L's range alone", async () => {
        const params = mount("cf");
        await fireEvent.change(screen.getByLabelText("From"), {target: {value: "2026-01-15"}});
        expect(params.cfFrom).toBe("2026-01-15");
        expect(params.from).toBe("2026-01-01");
    });

    it("opens the balance sheet on As of alone, with a Single date interval first", () => {
        mount("bs", {interval: "total"});
        expect(screen.getByLabelText<HTMLInputElement>("As of").value).toBe("2026-07-08");
        expect(intervalOptions()).toEqual(["Single date", "Monthly", "Quarterly", "Yearly"]);
        expect(screen.getByLabelText<HTMLSelectElement>("Interval").value).toBe("total");
        expect(screen.queryByLabelText("From")).toBeNull();
        expect(screen.queryByLabelText("To")).toBeNull();
        expect(screen.queryByLabelText("Number of periods")).toBeNull();
    });

    it("switches the balance sheet to multi-period and back, showing From only while it is on", async () => {
        // `$state`, so the bar re-renders on its own writes, as it does on the page.
        const params = $state<ReportParams>({...defaultReportParams("2026-07-08"), tab: "bs", interval: "total"});
        render(ReportControls, {params, maxDepth: 4});

        await fireEvent.change(screen.getByLabelText("Interval"), {target: {value: "quarterly"}});
        expect(params.interval).toBe("quarterly");
        const from = screen.getByLabelText<HTMLInputElement>("From");
        // The sheet's own start, the trailing year to As of; never later than As of.
        expect(from.value).toBe("2025-08-01");
        expect(from.max).toBe("2026-07-08");
        // From comes before As of, as a range reads.
        expect(from.compareDocumentPosition(screen.getByLabelText("As of")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

        await fireEvent.change(from, {target: {value: "2026-01-01"}});
        expect(params.bsFrom).toBe("2026-01-01");
        // The P&L's From is its own.
        expect(params.from).toBe("2026-01-01");
        expect(params.cfFrom).toBe("2025-08-01");

        await fireEvent.change(screen.getByLabelText("Interval"), {target: {value: "total"}});
        expect(params.interval).toBe("total");
        expect(screen.queryByLabelText("From")).toBeNull();
        // The chosen start is kept for the next switch.
        expect(params.bsFrom).toBe("2026-01-01");
    });

    it("leaves net worth on End + Periods with no Total on offer", () => {
        mount("nw", {interval: "yearly"});
        expect(screen.getByLabelText("End")).toBeDefined();
        expect(screen.getByLabelText("Number of periods")).toBeDefined();
        expect(screen.queryByLabelText("From")).toBeNull();
        expect(intervalOptions()).toEqual(["Monthly", "Quarterly", "Yearly"]);
    });
});

describe("COMPONENT ReportControls — the Commodities control", () => {
    // multi-currency.journal's commodities, as the engine lists them.
    const OFFER: ReportCommodities = {present: ["₹", "$", "€", "POINTS", "TOK", "AAPL", "SAP", "VTI"], showIn: ["₹", "$", "€"], hasCosts: true};

    afterEach(() => {
        keymap.reset();
    });

    it("shows on the balance sheet, the P&L, cash flow, net worth and Accounts", () => {
        for (const tab of ["bs", "is", "accounts", "cf", "nw"] as const) {
            render(ReportControls, {params: {...defaultReportParams("2026-07-08"), tab}, maxDepth: 4, commodities: OFFER});
            expect(screen.queryByTestId("commodities") !== null, tab).toBe(true);
            document.body.innerHTML = "";
        }
    });

    it("calls net worth's first Show in choice Market value", () => {
        render(ReportControls, {params: {...defaultReportParams("2026-07-08"), tab: "nw"}, maxDepth: 4, commodities: OFFER});
        expect(screen.getByTestId("commodities-label").textContent).toBe("Market value");
        document.body.innerHTML = "";
        render(ReportControls, {params: {...defaultReportParams("2026-07-08"), tab: "cf"}, maxDepth: 4, commodities: OFFER});
        expect(screen.getByTestId("commodities-label").textContent).toBe("As recorded");
    });

    it("is not offered without the report's block", () => {
        mount("bs");
        expect(screen.queryByTestId("commodities")).toBeNull();
    });

    it("writes the active tab's choice alone, tells the page, and sums it up when folded", async () => {
        const params = $state<ReportParams>({...defaultReportParams("2026-07-08"), tab: "is"});
        const onCommodities = vi.fn();
        render(ReportControls, {params, maxDepth: 4, commodities: OFFER, onCommodities});

        await fireEvent.click(screen.getByTestId("commodities-show-in-₹"));
        expect(params.commodities.is).toEqual({showIn: "₹", atCost: false, except: []});
        expect(params.commodities.bs).toEqual(AS_RECORDED);
        expect(onCommodities).toHaveBeenCalledWith("is", {showIn: "₹", atCost: false, except: []});
        await fireEvent.click(screen.getByTestId("commodities-include-TOK"));
        expect(screen.getByTestId("commodities-label").textContent?.trim()).toBe("In ₹ · 1 hidden");
        expect(screen.getByTestId("report-controls-summary").textContent).toContain("In ₹ · 1 hidden");
    });

    it("says in place why the engine refused the tab's choice", () => {
        const refusal = "cannot show this report in 'CHF': no price directive or cost connects any commodity on it to it";
        const base = defaultReportParams("2026-07-08");
        const params = {...base, tab: "is" as const, commodities: {...base.commodities, is: {showIn: "CHF", atCost: false, except: []}}};
        render(ReportControls, {params, maxDepth: 4, commodities: {present: [], showIn: [], hasCosts: false}, commoditiesRefusal: refusal});
        expect(screen.getByTestId("commodities-refused").textContent).toContain(refusal);
        expect(screen.getByTestId("commodities-show-in-recorded")).toBeTruthy();
    });

    it("its key unfolds the folded bar before opening the panel", async () => {
        render(ReportControls, {params: {...defaultReportParams("2026-07-08"), tab: "bs"}, maxDepth: 4, commodities: OFFER});
        expect(screen.getByTestId("report-controls").classList.contains("hidden")).toBe(true);
        keymap.handle(new KeyboardEvent("keydown", {key: "c", cancelable: true}));
        await tick();
        expect(screen.getByTestId("report-controls").classList.contains("hidden")).toBe(false);
        expect((screen.getByTestId("commodities") as HTMLDetailsElement).open).toBe(true);
    });
});
