// A table typed in an answer, made into a dataset to chart: which columns
// read as numbers, dates or text, and the exact amounts behind them.

import {describe, expect, it} from "vitest";
import {ANSWER_PROVENANCE, answerTableDataset, parseTypedAmount} from "./answerTable";
import {chartData, defaultChartChoice, chartSpec} from "./data";

describe("UNIT answer tables", () => {
    it("reads the ways a model types a number", () => {
        expect(parseTypedAmount("$1,234.56")).toEqual({commodity: "$", mantissa: 123456n, scale: 2});
        expect(parseTypedAmount("-$12")).toEqual({commodity: "$", mantissa: -12n, scale: 0});
        expect(parseTypedAmount("$-12.5")).toEqual({commodity: "$", mantissa: -125n, scale: 1});
        expect(parseTypedAmount("(1,000)")).toEqual({commodity: "", mantissa: -1000n, scale: 0});
        expect(parseTypedAmount("1,234.50 EUR")).toEqual({commodity: "EUR", mantissa: 123450n, scale: 2});
        expect(parseTypedAmount("12.5%")).toEqual({commodity: "%", mantissa: 125n, scale: 1});
        expect(parseTypedAmount("€ 40")).toEqual({commodity: "€", mantissa: 40n, scale: 0});
    });

    it("refuses what isn't one number", () => {
        for (const text of ["groceries", "$1 EUR", "(12", "--3", "1 2", "2025-01", "", "$"]) expect(parseTypedAmount(text)).toBeNull();
    });

    it("types each column from every filled cell", () => {
        const data = answerTableDataset(
            "t1",
            "Spending",
            ["Month", "Groceries", "Trips", "Note"],
            [
                ["2025-01", "$410.20", "3", "ok"],
                ["2025-02", "—", "", "12"],
                ["2025-03", "$385", "4", "high"],
            ]
        );
        expect(data.columns).toEqual([
            {name: "Month", kind: "date"},
            {name: "Groceries", kind: "amount"},
            {name: "Trips", kind: "int"},
            {name: "Note", kind: "text"},
        ]);
        expect(data.rows[0]).toEqual(["2025-01", {display: "$410.20", amounts: [{commodity: "$", qty: {m: 41020n, p: 2}}]}, 3, "ok"]);
        expect(data.rows[1]).toEqual(["2025-02", null, null, "12"]);
        expect(data).toMatchObject({total: 3, offset: 0, command: null, truncated: false, provenance: [ANSWER_PROVENANCE]});
    });

    it("names blank and repeated headers so a chart can pick them", () => {
        expect(answerTableDataset("t1", "x", ["", "Total", "Total"], [["a", "1", "2"]]).columns.map((c) => c.name)).toEqual(["Column 1", "Total", "Total (2)"]);
    });

    it("charts straight away", () => {
        const data = answerTableDataset(
            "t1",
            "x",
            ["Category", "Amount"],
            [
                ["Food", "$10"],
                ["Rent", "$1,200"],
            ]
        );
        const choice = defaultChartChoice(data.columns);
        expect(choice).toEqual({kind: "bar", x: "Category", y: ["Amount"]});
        const chart = chartData(data.columns, data.rows, chartSpec(choice!));
        expect(chart.ok).toBe(true);
    });
});
