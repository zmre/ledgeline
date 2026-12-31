// The Income / Expenses / Net big numbers for a book written in bare numbers
// (`2,500.00`, no symbol): the engine serves its amounts under the commodity
// `""`, and they must read as plain numbers — never as dollars, whether the
// view has figures or is empty.

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it, vi} from "vitest";
import {dec} from "#lib/domain/money.js";
import type {AmountStyle} from "#lib/domain/types.js";
import type {JournalSummary} from "#lib/journalView/types.js";
import BigNumbers from "./BigNumbers.svelte";

// The journal is a bare-number book: its dominant commodity is "".
vi.mock("#lib/stores/journal.svelte.js", () => ({journal: {dominantCommodity: ""}}));

const BARE: AmountStyle = {side: "L", spaced: false, precision: 2, decimalPoint: ".", digitGroups: [",", [3]]};

function summary(): JournalSummary {
    return {
        generation: "g-1",
        total: 4,
        transfers: 0,
        visibleNet: [],
        commodities: [""],
        perCommodity: [
            {commodity: "", style: BARE, income: dec(250_000, 2), expenses: dec(128_411, 2), net: dec(121_589, 2), categories: ["expense", "revenue"]},
        ],
        maxDepth: 2,
        primary: "",
        debitCredit: [],
        review: null,
        recognitionHidden: 0,
        recognitionGrouped: 0,
    };
}

/** The big figure under a stat's label. */
const figure = (label: string): string => screen.getByText(label).parentElement?.querySelector(".stat-value")?.textContent?.trim() ?? "";

describe("UNIT BigNumbers — the bare-number commodity", () => {
    it("shows the figures as plain grouped numbers, with no currency", () => {
        render(BigNumbers, {summary: summary()});
        expect(figure("Income")).toBe("2,500.00");
        expect(figure("Expenses")).toBe("1,284.11");
        expect(figure("Net")).toBe("1,215.89");
        expect(document.body.textContent).not.toContain("$");
    });

    it("shows an empty view as plain zeros in the journal's own commodity, not as $0.00", () => {
        render(BigNumbers, {summary: {...summary(), commodities: [], perCommodity: []}});
        expect(figure("Income")).toBe("0.00");
        expect(document.body.textContent).not.toContain("$");
    });

    it("shows no figure at all, not zeros, before the first answer", () => {
        render(BigNumbers, {summary: null});
        expect([figure("Income"), figure("Expenses"), figure("Net")]).toEqual(["…", "…", "…"]);
    });
});

describe("UNIT BigNumbers — the lead commodity", () => {
    it("leads with the engine's primary, not the most-used commodity", () => {
        const RUPEE: AmountStyle = {...BARE};
        render(BigNumbers, {
            summary: {
                ...summary(),
                commodities: ["$", "₹"],
                perCommodity: [
                    {commodity: "$", style: BARE, income: dec(0, 0), expenses: dec(0, 0), net: dec(0, 0), categories: ["asset"]},
                    {
                        commodity: "₹",
                        style: RUPEE,
                        income: dec(45_000_000, 2),
                        expenses: dec(650_000, 2),
                        net: dec(44_350_000, 2),
                        categories: ["expense", "revenue"],
                    },
                ],
                primary: "₹",
            },
        });
        expect(figure("Income")).toBe("₹450,000.00");
        expect(document.body.textContent).not.toContain("$0.00");
    });
});

describe("UNIT BigNumbers — as a column beside the chart", () => {
    const rows = (): string[][] =>
        [...document.querySelectorAll("dl > div")].map((row) =>
            [...row.querySelectorAll("dt, [data-figure], dd > span")].map((cell) => cell.textContent?.trim() ?? "")
        );

    it("keeps every figure, with the other commodities under their own", () => {
        render(BigNumbers, {
            column: true,
            summary: {
                ...summary(),
                commodities: ["$", "₹"],
                perCommodity: [
                    {commodity: "$", style: BARE, income: dec(250_000, 2), expenses: dec(128_411, 2), net: dec(121_589, 2), categories: ["expense"]},
                    {commodity: "₹", style: BARE, income: dec(0, 0), expenses: dec(5_000, 2), net: dec(-5_000, 2), categories: ["expense"]},
                ],
                primary: "$",
            },
        });
        expect(rows()).toEqual([
            ["Income", "$2,500.00"],
            ["Expenses", "$1,284.11", "₹50.00"],
            ["Net", "$1,215.89", "₹-50.00"],
        ]);
    });

    it("shows no figure before the first answer", () => {
        render(BigNumbers, {summary: null, column: true});
        expect(rows().map((row) => row[1])).toEqual(["…", "…", "…"]);
    });
});
