// The assistant's dataset workbook through a real exceljs round
// trip: amounts are numbers with the reports' number formats, mixed amounts
// the reports' text fallback, and a Notes sheet says how the result was made.

import {describe, expect, it} from "vitest";
import {Workbook} from "exceljs";
import {amount, dataset} from "#ui/assistant/results/fixtures.js";
import {buildDatasetWorkbook, sheetName} from "./xlsx";

async function readBack(built: Workbook): Promise<Workbook> {
    const loaded = new Workbook();
    await loaded.xlsx.load((await built.xlsx.writeBuffer()) as never);
    return loaded;
}

describe("UNIT buildDatasetWorkbook", () => {
    it("writes the table with amounts as real numbers and the reports' formats", async () => {
        const book = await readBack(await buildDatasetWorkbook(dataset(), {exported: "2026-11-27 10:00"}));
        const ws = book.getWorksheet("Card spending by payee");
        if (ws === undefined) throw new Error("sheet missing");
        expect(ws.getCell("A1").value).toBe("Card spending by payee");
        expect(ws.getCell("A2").value).toBe("hledger register liabilities:card -O json → group by payee → top 10");
        expect([1, 2, 3, 4].map((c) => ws.getCell(4, c).value)).toEqual(["payee", "date", "total", "count"]);
        expect(ws.getCell("A5").value).toBe("Grocer");
        expect(ws.getCell("C5").value).toBe(1234.5);
        expect(typeof ws.getCell("C5").value).toBe("number");
        expect(ws.getCell("C5").numFmt).toBe('"$"#,##0.00');
        expect(ws.getCell("C7").value).toBe(-20);
        expect(ws.getCell("D5").value).toBe(12);
        expect(ws.getCell("B7").value).toBeNull();
    });

    it("writes a mixed amount as the reports' text fallback", async () => {
        const mixed = dataset({rows: [["x", null, amount("$1.00, 2.50 EUR", ["$", 100n, 2], ["EUR", 250n, 2]), 1]]});
        const ws = (await readBack(await buildDatasetWorkbook(mixed, {exported: "now"}))).getWorksheet("Card spending by payee");
        expect(ws?.getCell("C5").value).toBe("1.00 $, 2.50 EUR");
    });

    it("adds a Notes sheet with the title, every step, the command and the date", async () => {
        const book = await readBack(await buildDatasetWorkbook(dataset({truncated: true}), {exported: "2026-11-27 10:00"}));
        const notes = book.getWorksheet("Notes");
        if (notes === undefined) throw new Error("notes missing");
        const lines: string[] = [];
        notes.eachRow((row) => lines.push(`${String(row.getCell(1).value)}: ${String(row.getCell(2).value)}`));
        expect(lines).toEqual([
            "Title: Card spending by payee",
            "Made by: hledger register liabilities:card -O json",
            "Step 2: group by payee",
            "Step 3: top 10",
            "hledger command: hledger register liabilities:card",
            "Rows: 3",
            "Note: The assistant cut this result short when it made it.",
            "Exported: 2026-11-27 10:00",
            "From: Made by Ledgeline's assistant from your books.",
        ]);
    });

    it("leaves the command out when there is none", async () => {
        const book = await readBack(await buildDatasetWorkbook(dataset({command: null}), {exported: "now"}));
        const labels: string[] = [];
        book.getWorksheet("Notes")?.eachRow((row) => labels.push(String(row.getCell(1).value)));
        expect(labels).not.toContain("hledger command");
    });

    it("makes a legal sheet name from any title", () => {
        expect(sheetName("Spending: Q1/Q2 [draft]?")).toBe("Spending Q1 Q2 draft");
        expect(sheetName("x".repeat(40))).toHaveLength(31);
        expect(sheetName("***")).toBe("Result");
        expect(sheetName("Notes")).toBe("Result");
        // Excel keeps "History" for itself, and takes no quotation mark at either end.
        expect(sheetName("History")).toBe("Result");
        expect(sheetName("'Rent' and 'food'")).toBe("Rent' and 'food");
        expect(sheetName("Projected Income Statement — O'Brien")).toBe("Projected Income Statement — O");
    });
});
