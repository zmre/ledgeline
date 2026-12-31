// The statement of cash flows, mounted over a literal statement:
// the section layout, the columns, folding, the cash detail kept open, and the
// warning that only appears when a posting date splits a transaction.

import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {CASH_FLOW, CASH_FLOW_TOTAL, flow} from "#lib/testing/cashFlowFixture.js";
import {expectSharedGrid} from "#lib/testing/statementGrid.js";
import CashFlowStatementView from "./CashFlowStatementView.svelte";

const openFromReport = vi.hoisted(() => vi.fn(() => Promise.resolve()));
vi.mock("#lib/journal/openJournal.js", () => ({openFromReport}));

async function press(key: string): Promise<void> {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    await tick();
}

afterEach(() => {
    openFromReport.mockClear();
    keymap.reset();
});

const STYLES = new Map();
const mount = (report = CASH_FLOW) => render(CashFlowStatementView, {props: {report, styles: STYLES, base: "$"}});

/** The row labels of one block, in screen order. */
const rowLabels = (testid: string): string[] =>
    [...screen.getByTestId(testid).querySelectorAll("tbody tr th")].map((th) => th.textContent?.replace(/▶/g, "").trim() ?? "");

describe("COMPONENT CashFlowStatementView", () => {
    it("lays out operating, investing and financing, net income first", () => {
        mount();
        expect(screen.getByTestId("cf-section-operating")).toBeDefined();
        expect(screen.getByTestId("cf-section-investing")).toBeDefined();
        expect(screen.getByTestId("cf-section-financing")).toBeDefined();
        expect(rowLabels("cf-section-operating")[0]).toBe("Net income");
        expect(screen.getByTestId("cf-section-operating").textContent).toContain("Net cash from operating activities");
    });

    it("prints one column per period plus a Total, and a single Amount on Interval = Total", () => {
        const {unmount} = mount();
        const heads = [...screen.getByTestId("cf-section-operating").querySelectorAll("thead th")].map((th) => th.textContent?.trim());
        expect(heads.slice(1)).toEqual(["Jan 2026", "Feb 2026", "Mar 2026", "Total"]);
        unmount();

        mount(CASH_FLOW_TOTAL);
        const single = [...screen.getByTestId("cf-section-operating").querySelectorAll("thead th")].map((th) => th.textContent?.trim());
        expect(single.slice(1)).toEqual(["Amount"]);
    });

    it("reads the net change, and the beginning and ending cash with the detail open", () => {
        mount();
        expect(screen.getByTestId("cf-net-change").textContent).toContain("$9,500.00");
        expect(rowLabels("cf-cash-beginning")).toEqual(["Beginning cash", "Operating cash", "Checking", "Savings", "Petty Cash"]);
        expect(screen.getByTestId("cf-cash-ending").textContent).toContain("$19,500.00");
    });

    it("opens a group line to its accounts", async () => {
        mount();
        expect(rowLabels("cf-section-operating")).not.toContain("Card");
        await fireEvent.click(screen.getByRole("button", {name: /Payables/}));
        expect(rowLabels("cf-section-operating")).toContain("Card");
        // The label reads as the engine's outline; the full path is on hover.
        const card = [...screen.getByTestId("cf-section-operating").querySelectorAll("tbody th span[title]")].find((el) => el.textContent?.trim() === "Card");
        expect(card?.getAttribute("title")).toBe("liabilities:card");
    });

    it("folds the cash detail under both blocks at once", async () => {
        mount();
        const [beginning] = screen.getAllByRole("button", {name: /Operating cash/});
        await fireEvent.click(beginning);
        expect(rowLabels("cf-cash-beginning")).toEqual(["Beginning cash", "Operating cash", "Petty Cash"]);
        expect(rowLabels("cf-cash-ending")).toEqual(["Ending cash", "Operating cash", "Petty Cash"]);
    });

    it("warns only when the statement does not reconcile column by column", () => {
        const {unmount} = mount();
        expect(screen.queryByTestId("cf-unreconciled")).toBeNull();
        unmount();
        mount({...CASH_FLOW, reconciles: false});
        const note = screen.getByTestId("cf-unreconciled");
        expect(note.textContent).toContain("posting date");
        // A footnote under everything, not a banner over the statement.
        expect(note.parentElement?.lastElementChild).toBe(note);
        expect(note.getAttribute("role")).toBe("note");
    });

    it("leaves out the exchange-rate line when there is none", () => {
        mount();
        expect(screen.queryByTestId("cf-exchange")).toBeNull();
    });

    it("explains a filtered statement's own line, and has none otherwise", () => {
        mount();
        expect(screen.queryByTestId("cf-rest")).toBeNull();
        render(CashFlowStatementView, {props: {report: {...CASH_FLOW, fromRest: flow([100, 0, 0])}, styles: STYLES, base: "$"}});
        expect(screen.getByTestId("cf-rest").textContent).toContain("From the rest of your books");
        expect(screen.getByRole("button", {name: /From the rest of your books/})).toBeTruthy();
    });

    // The exchange-rate and net-change lines used to be bare one-row tables
    // under the browser's auto layout: their figures sat wherever their own
    // label width put them, under no heading.
    it("puts every block, the ruled lines included, on one column template with its own headings", () => {
        render(CashFlowStatementView, {props: {report: {...CASH_FLOW, exchange: flow([1, 0, 0])}, styles: STYLES, base: "$", projectedFrom: 2}});
        const blocks = [
            ...screen
                .getByTestId("cf-scroller")
                .querySelectorAll("[data-testid^='cf-section-'],[data-testid^='cf-cash-'],[data-testid='cf-exchange'],[data-testid='cf-net-change']"),
        ];
        expect(blocks.map((block) => block.getAttribute("data-testid"))).toEqual([
            "cf-section-operating",
            "cf-section-investing",
            "cf-section-financing",
            "cf-exchange",
            "cf-net-change",
            "cf-cash-beginning",
            "cf-cash-ending",
        ]);
        expectSharedGrid(blocks, 4, true);
        const heads = [...screen.getByTestId("cf-net-change").querySelectorAll("thead tr:not([data-testid]) th")].map((th) => th.textContent?.trim());
        expect(heads.slice(1)).toEqual(["Jan 2026", "Feb 2026", "Mar 2026", "Total"]);
    });

    it("leaves Interval = Total on auto layout, the ruled lines without headings", () => {
        mount(CASH_FLOW_TOTAL);
        expect(screen.getByTestId("cash-flow-statement").querySelector("colgroup")).toBeNull();
        expect(screen.getByTestId("cf-net-change").querySelector("thead")).toBeNull();
    });

    it("walks rows with j, opens a line with Enter, and drills an account into the journal for the report's dates", async () => {
        mount();
        await press("j"); // Net income: nothing to open or drill
        await press("Enter");
        expect(openFromReport).not.toHaveBeenCalled();

        await press("j"); // accumulated depreciation, a single account
        await press("Enter");
        expect(openFromReport).toHaveBeenCalledWith({accounts: ["assets:equipment:accum-depreciation"], from: "2026-01-01", to: "2026-03-31"});

        await press("j");
        await press("j");
        await press("j"); // Payables, a group line
        await press("Enter");
        expect(rowLabels("cf-section-operating")).toContain("Payable");
    });
});
