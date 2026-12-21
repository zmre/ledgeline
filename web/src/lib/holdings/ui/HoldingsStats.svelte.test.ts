// The stat tiles: a windowed Gain % says what it is measured against (so it is not
// mistaken for the time-weighted Performance line); the all-time figure, a gain
// over cost, does not.

import {render, screen} from "@testing-library/svelte";
import {describe, expect, it} from "vitest";
import {dec, type Dec} from "#lib/domain/money.js";
import type {HoldingsReport} from "#lib/holdings/types.js";
import HoldingsStats from "./HoldingsStats.svelte";

const format = (qty: Dec): string => `$${(Number(qty.m) / 10 ** qty.p).toFixed(2)}`;

const totals: HoldingsReport["totals"] = {
    marketValue: dec(110000n, 2),
    basis: dec(100000n, 2),
    gain: dec(10000n, 2),
    gainPct: 10,
    realised: null,
};

describe("COMPONENT HoldingsStats", () => {
    it("marks a windowed Gain % with what it is measured against, and explains it", () => {
        render(HoldingsStats, {totals, holdings: [], format, gainPeriod: "12mo"});
        const note = screen.getByTestId("gain-pct-note");
        expect(note.textContent).toBe("vs. start value + cost added");
        expect(note.parentElement?.getAttribute("data-tip")).toContain("time-weighted");
    });

    it("leaves the all-time unrealized gain % unmarked", () => {
        render(HoldingsStats, {totals, holdings: [], format, gainPeriod: "all"});
        expect(screen.queryByTestId("gain-pct-note")).toBeNull();
    });

    it("shows the realized gain beside the unrealized, as hledger's holdings splits them", () => {
        render(HoldingsStats, {totals: {...totals, realised: dec(7500n, 2)}, holdings: [], format, gainPeriod: "all"});
        const titles = [...screen.getByTestId("holdings-stats").querySelectorAll(".stat-title")].map((title) => title.textContent);
        expect(titles).toEqual(["Market value", "Cost basis", "Unrealized gain", "Unrealized gain %", "Realized gain"]);
        expect(screen.getByText("$75.00")).toBeTruthy();
        // No position closed: no note.
        expect(screen.queryByTestId("realised-note")).toBeNull();
    });

    it("names the sold-out positions whose gain is in the realized total", () => {
        render(HoldingsStats, {
            totals: {...totals, realised: dec(500n, 2)},
            holdings: [],
            closed: [{symbol: "B", name: "Bravo", realised: dec(500n, 2)}],
            format,
            gainPeriod: "ytd",
        });
        const note = screen.getByTestId("realised-note");
        expect(note.textContent).toBe("incl. 1 sold out");
        expect(note.parentElement?.getAttribute("data-tip")).toContain("Bravo $5.00");
    });

    it("names what the price and the exchange rate each made of a converted gain", () => {
        render(HoldingsStats, {totals: {...totals, priceGain: dec(7000n, 2), currencyGain: dec(3000n, 2)}, holdings: [], format, gainPeriod: "all"});
        const note = screen.getByTestId("gain-split-note");
        expect(note.textContent).toBe("price +$70.00 · FX +$30.00");
        expect(note.parentElement?.getAttribute("data-tip")).toContain("purchase date");
    });

    it("says nothing of a split as recorded", () => {
        render(HoldingsStats, {totals, holdings: [], format, gainPeriod: "all"});
        expect(screen.queryByTestId("gain-split-note")).toBeNull();
    });

    it("formats a sold-out position in its own currency", () => {
        render(HoldingsStats, {
            totals: {...totals, realised: dec(500n, 2)},
            holdings: [],
            closed: [{symbol: "B", name: "Bravo", currency: "€", realised: dec(500n, 2)}],
            format: (qty: Dec, commodity = "$") => `${commodity}${(Number(qty.m) / 10 ** qty.p).toFixed(2)}`,
            gainPeriod: "all",
        });
        expect(screen.getByTestId("realised-note").parentElement?.getAttribute("data-tip")).toContain("Bravo €5.00");
    });
});
