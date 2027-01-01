import {render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {describe, expect, it, vi} from "vitest";
import type {ChartBar, ChartBars as Bars} from "#lib/journalView/types.js";
import ChartBars from "./ChartBars.svelte";

const bar = (name: string | null, value: number): ChartBar => ({name, value, formatted: `$${value.toFixed(2)}`, transactions: 2});
const BARS: Bars = {
    by: "payee",
    total: {value: 200, formatted: "$200.00"},
    rows: [bar("Corner Cafe", 100), bar(null, 60)],
    other: {count: 2, value: 40, formatted: "$40.00"},
    rest: [bar("Dale Bakery", 30), bar("Fern Florist", 10)],
};
const texts = (): string[] => screen.getAllByRole("button").map((row) => (row.textContent ?? "").replace(/\s+/g, " ").trim());

describe("COMPONENT ChartBars", () => {
    it("names each bar, with its amount and its part, and the rest as one", () => {
        render(ChartBars, {bars: BARS, onPick: () => {}});
        expect(texts()).toEqual(["Corner Cafe $100.00 50%", "(no payee) $60.00 30%", "Other (2 payees) $40.00 20%"]);
    });

    it("opens the rest to the full list, keeping the focus, and closes again", async () => {
        render(ChartBars, {bars: BARS, onPick: () => {}});
        const other = screen.getByRole("button", {name: /^Other/});
        other.focus();
        other.click();
        await tick();
        expect(texts().slice(0, 4)).toEqual(["Corner Cafe $100.00 50%", "(no payee) $60.00 30%", "Dale Bakery $30.00 15%", "Fern Florist $10.00 5%"]);
        const fewer = screen.getByRole("button", {name: "Show fewer"});
        expect(document.activeElement).toBe(fewer);
        fewer.click();
        await tick();
        expect(texts()).toHaveLength(3);
    });

    it("draws a refund to the left, and then gives no parts", () => {
        const refunded = {...BARS, rows: [bar("Corner Cafe", 300), bar("Skylark Air", -100)], other: null, rest: []};
        render(ChartBars, {bars: refunded, onPick: () => {}});
        expect(texts()).toEqual(["Corner Cafe $300.00", "Skylark Air $-100.00"]);
        const [paid, back] = screen.getAllByTestId("insights-bar");
        expect([paid.style.left, paid.style.width]).toEqual(["25%", "75%"]);
        expect([back.style.left, back.style.width]).toEqual(["0%", "25%"]);
    });

    it("hands back the bar that is clicked", () => {
        const onPick = vi.fn();
        render(ChartBars, {bars: BARS, onPick});
        screen.getByRole("button", {name: /^\(no payee\)/}).click();
        expect(onPick).toHaveBeenCalledWith(BARS.rows[1]);
    });
});
