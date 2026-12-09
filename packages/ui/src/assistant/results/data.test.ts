// The results pane's pure logic (plan 49 §6.2): exact sorting, what a chart
// may draw (and what it must refuse), the waterfall's running total.

import {describe, expect, it} from "vitest";
import type {DatasetCell, DatasetColumn} from "../types";
import {
    cellText,
    chartData,
    chartSpec,
    compareCells,
    defaultChartChoice,
    fileStem,
    MAX_PIE_SLICES,
    PIE_TOO_MANY,
    sortRows,
    waterfall,
    WATERFALL_TOTAL,
    withChartKind,
    withChartValue,
    withChartX,
    type ChartChoice,
} from "./data";
import {amount, dataset} from "./fixtures";

const usd = (m: bigint, p = 2) => amount(`$${m}`, ["$", m, p]);

describe("UNIT results data", () => {
    describe("compareCells / sortRows", () => {
        it("compares amounts exactly, past where a float can tell them apart", () => {
            const a = usd(12345678901234567890n);
            const b = usd(12345678901234567891n);
            expect(Number(a.amounts[0].qty.m) / 100).toBe(Number(b.amounts[0].qty.m) / 100);
            expect(compareCells(a, b, "amount")).toBeLessThan(0);
            expect(compareCells(b, a, "amount")).toBeGreaterThan(0);
        });

        it("compares amounts at different places by value", () => {
            expect(compareCells(usd(150n, 2), usd(15n, 1), "amount")).toBe(0);
            expect(compareCells(usd(151n, 2), usd(15n, 1), "amount")).toBeGreaterThan(0);
        });

        it("puts single-commodity amounts before mixed ones", () => {
            const mixed = amount("$1, 2 EUR", ["$", 100n, 2], ["EUR", 200n, 2]);
            expect(compareCells(usd(999999n), mixed, "amount")).toBeLessThan(0);
        });

        it("sorts either way with empty cells last, stably", () => {
            const rows: DatasetCell[][] = [
                ["b", usd(300n)],
                ["a", null],
                ["c", usd(-100n)],
                ["d", usd(300n)],
            ];
            expect(sortRows(rows, 1, "amount", "asc").map((r) => r[0])).toEqual(["c", "b", "d", "a"]);
            expect(sortRows(rows, 1, "amount", "desc").map((r) => r[0])).toEqual(["b", "d", "c", "a"]);
            expect(sortRows(rows, 0, "text", "desc").map((r) => r[0])).toEqual(["d", "c", "b", "a"]);
            expect(rows.map((r) => r[0])).toEqual(["b", "a", "c", "d"]);
        });

        it("sorts whole numbers numerically and text naturally", () => {
            expect(sortRows([[10], [9], [100]], 0, "int", "asc")).toEqual([[9], [10], [100]]);
            expect(sortRows([["item 10"], ["item 9"]], 0, "text", "asc")).toEqual([["item 9"], ["item 10"]]);
        });

        it("shows an amount's own display text", () => {
            expect(cellText(amount("$1,234.50", ["$", 123450n, 2]))).toBe("$1,234.50");
            expect(cellText(null)).toBe("");
            expect(cellText(7)).toBe("7");
        });
    });

    describe("chartData", () => {
        const d = dataset();

        it("plots the exact quantity m/p as a number, one series per y column", () => {
            const chart = chartData(d.columns, d.rows, {kind: "bar", x: "payee", y: ["total", "count"]});
            expect(chart).toEqual({
                ok: true,
                kind: "bar",
                x: "payee",
                rows: [
                    {x: "Grocer", values: {total: 1234.5, count: 12}},
                    {x: "Cafe", values: {total: 45.1, count: 3}},
                    {x: "Refund", values: {total: -20, count: 1}},
                ],
                series: [
                    {key: "total", commodity: "$"},
                    {key: "count", commodity: null},
                ],
            });
        });

        it("refuses a cell with several commodities rather than plot one", () => {
            const columns: DatasetColumn[] = [
                {name: "k", kind: "text"},
                {name: "v", kind: "amount"},
            ];
            const chart = chartData(columns, [["a", amount("$1, 2 EUR", ["$", 100n, 2], ["EUR", 200n, 2])]], {kind: "line", x: "k", y: ["v"]});
            expect(chart).toEqual({ok: false, message: 'Can\'t chart "v": row 1 holds several commodities. Ask for one commodity, or for a table.'});
        });

        it("refuses a column that changes commodity between rows", () => {
            const columns: DatasetColumn[] = [
                {name: "k", kind: "text"},
                {name: "v", kind: "amount"},
            ];
            const rows = [
                ["a", amount("$1", ["$", 1n, 0])],
                ["b", amount("1 EUR", ["EUR", 1n, 0])],
            ];
            expect(chartData(columns, rows, {kind: "bar", x: "k", y: ["v"]})).toMatchObject({ok: false, message: expect.stringContaining("mixes $ and EUR")});
        });

        it("refuses missing and non-number columns", () => {
            expect(chartData(d.columns, d.rows, {kind: "bar", x: "nope", y: ["total"]})).toEqual({ok: false, message: 'The dataset has no column "nope".'});
            expect(chartData(d.columns, d.rows, {kind: "bar", x: "payee", y: ["date"]})).toMatchObject({
                ok: false,
                message: expect.stringContaining("isn't a number column"),
            });
        });

        it("gives the engine's guidance for a pie with too many slices, and refuses negative slices", () => {
            const many = Array.from({length: MAX_PIE_SLICES + 1}, (_, i) => [`p${i}`, null, usd(BigInt(i + 1)), 1]);
            expect(chartData(d.columns, many, {kind: "pie", x: "payee", y: ["total"]})).toEqual({ok: false, message: PIE_TOO_MANY});
            expect(chartData(d.columns, d.rows, {kind: "pie", x: "payee", y: ["total"]})).toMatchObject({
                ok: false,
                message: expect.stringContaining("negative"),
            });
            expect(chartData(d.columns, d.rows.slice(0, 2), {kind: "pie", x: "payee", y: ["total", "count"]})).toMatchObject({ok: false});
            expect(chartData(d.columns, d.rows.slice(0, 2), {kind: "pie", x: "payee", y: ["total"]})).toMatchObject({ok: true});
        });

        it("reads an empty y cell as zero", () => {
            const columns: DatasetColumn[] = [
                {name: "k", kind: "text"},
                {name: "v", kind: "amount"},
            ];
            expect(chartData(columns, [["a", null]], {kind: "bar", x: "k", y: ["v"]})).toMatchObject({ok: true, rows: [{x: "a", values: {v: 0}}]});
        });
    });

    it("builds a waterfall as a running total, then the total from zero", () => {
        const bars = waterfall(
            [
                {x: "Jan", values: {v: 100}},
                {x: "Feb", values: {v: -30}},
                {x: "Mar", values: {v: 50}},
            ],
            "v"
        );
        expect(bars).toEqual([
            {x: "Jan", start: 0, end: 100, delta: 100, step: "up"},
            {x: "Feb", start: 100, end: 70, delta: -30, step: "down"},
            {x: "Mar", start: 70, end: 120, delta: 50, step: "up"},
            {x: WATERFALL_TOTAL, start: 0, end: 120, delta: 120, step: "total"},
        ]);
    });

    it("makes safe filenames from titles", () => {
        expect(fileStem("Card spending by payee (2026)")).toBe("card-spending-by-payee-2026");
        expect(fileStem("../../etc/passwd")).toBe("etc-passwd");
        expect(fileStem("Café — Ümlaut")).toBe("cafe-umlaut");
        expect(fileStem("!!!")).toBe("assistant-result");
        expect(fileStem("x".repeat(200))).toHaveLength(80);
    });

    describe("charting a result yourself", () => {
        const columns: DatasetColumn[] = dataset().columns;

        it("defaults to the first date or text column across, every number column as values", () => {
            expect(defaultChartChoice(columns)).toEqual({kind: "bar", x: "payee", y: ["total", "count"]});
            const monthly: DatasetColumn[] = [
                {name: "total", kind: "amount"},
                {name: "month", kind: "date"},
                {name: "budget", kind: "amount"},
            ];
            expect(defaultChartChoice(monthly)).toEqual({kind: "line", x: "month", y: ["total", "budget"]});
            expect(defaultChartChoice([{name: "account", kind: "account"}])).toEqual({kind: "bar", x: "account", y: []});
        });

        it("falls back to the first column across when every column is a number, and to nothing with no columns", () => {
            const numbers: DatasetColumn[] = [
                {name: "year", kind: "int"},
                {name: "total", kind: "amount"},
            ];
            expect(defaultChartChoice(numbers)).toEqual({kind: "bar", x: "year", y: ["total"]});
            expect(defaultChartChoice([])).toBeNull();
        });

        it("builds the spec show_chart sends, and chartData draws it", () => {
            const choice = defaultChartChoice(columns);
            if (choice === null) throw new Error("no default");
            const spec = chartSpec(choice);
            expect(spec).toEqual({kind: "bar", x: "payee", y: ["total", "count"]});
            const drawn = chartData(columns, dataset().rows, spec);
            expect(drawn.ok && drawn.series.map((s) => s.key)).toEqual(["total", "count"]);
        });

        it("keeps one value for a pie or waterfall, and ticking another replaces it", () => {
            const pie = withChartKind({kind: "bar", x: "payee", y: ["total", "count"]}, "pie");
            expect(pie).toEqual({kind: "pie", x: "payee", y: ["total"]});
            expect(withChartValue(pie, columns, "count", true).y).toEqual(["count"]);
            expect(withChartKind(pie, "line").y).toEqual(["total"]);
        });

        it("keeps values in column order, and never the X column", () => {
            let choice: ChartChoice = {kind: "line", x: "date", y: ["count"]};
            choice = withChartValue(choice, columns, "total", true);
            expect(choice.y).toEqual(["total", "count"]);
            expect(withChartValue(choice, columns, "date", true)).toBe(choice);
            expect(withChartValue(choice, columns, "count", false).y).toEqual(["total"]);
            expect(withChartX(choice, "total")).toEqual({kind: "line", x: "total", y: ["count"]});
        });

        it("refuses what the model's charts refuse: text values, no values", () => {
            expect(chartData(columns, dataset().rows, chartSpec({kind: "bar", x: "date", y: ["payee"]}))).toEqual({
                ok: false,
                message: "\"payee\" isn't a number column, so it can't be charted.",
            });
            expect(chartData(columns, dataset().rows, chartSpec({kind: "bar", x: "payee", y: []}))).toEqual({
                ok: false,
                message: "Pick a value column to chart.",
            });
        });
    });
});
