// Reporter's tables workbook (plan 57 §4.2, R6) through a real exceljs round
// trip: a Cover sheet, one sheet per table with deduplicated names, numbers
// with formats `numberFormat` could have made (and nothing a journal's
// commodity smuggled in), total rows bold, nested rows indented.

import {describe, expect, it} from "vitest";
import {Workbook} from "exceljs";
import {buildTablesWorkbook, numberFormat, uniqueSheetName, type TableSheet} from "./xlsx";

async function readBack(built: Workbook): Promise<Workbook> {
    const loaded = new Workbook();
    await loaded.xlsx.load((await built.xlsx.writeBuffer()) as never);
    return loaded;
}

const COVER = {
    title: "Health",
    rows: [
        ["Report", "reports/health.md"],
        ["Journal", "all.journal"],
        ["Exported", "2026-12-07 10:00"],
    ] as [string, string][],
};

function table(name: string, rows: TableSheet["rows"] = []): TableSheet {
    return {name, header: ["Account", "Dec 2026"], rows};
}

describe("UNIT uniqueSheetName", () => {
    it("drops Excel's forbidden characters, caps at 31 and numbers repeats", () => {
        const taken = new Set<string>(["cover"]);
        expect(uniqueSheetName("Miles / week?", taken)).toBe("Miles week");
        expect(uniqueSheetName("miles WEEK", taken)).toBe("miles WEEK (2)");
        expect(uniqueSheetName("Cover", taken)).toBe("Cover (2)");
        const long = "A very long block title that goes on and on";
        const first = uniqueSheetName(long, taken);
        const second = uniqueSheetName(long, taken);
        expect(first.length).toBeLessThanOrEqual(31);
        expect(second.length).toBeLessThanOrEqual(31);
        expect(second.endsWith(" (2)")).toBe(true);
        expect(uniqueSheetName("", taken)).toBe("Table");
        expect(uniqueSheetName("[:*]", taken)).toBe("Table (2)");
    });
});

describe("UNIT buildTablesWorkbook", () => {
    it("writes a cover sheet, then one sheet per table in order", async () => {
        const book = await readBack(await buildTablesWorkbook(COVER, [table("Miles"), table("Miles"), table("Weight")]));
        expect(book.worksheets.map((ws) => ws.name)).toEqual(["Cover", "Miles", "Miles (2)", "Weight"]);
        const cover = book.getWorksheet("Cover");
        if (cover === undefined) throw new Error("no cover");
        expect(cover.getCell("A1").value).toBe("Health");
        expect(cover.getCell("A1").font?.bold).toBe(true);
        expect([3, 4, 5].map((r) => [cover.getCell(r, 1).value, cover.getCell(r, 2).value])).toEqual(COVER.rows);
    });

    it("styles the header, keeps numbers numbers and bolds total rows", async () => {
        const money = numberFormat("$", 2, 2);
        const sheet = table("Spending", [
            {cells: ["expenses", {value: 1234.5, format: money}], depth: 0},
            {cells: ["food", {value: 1000, format: money}], depth: 1},
            {cells: ["runs", 12], depth: null},
            {cells: ["note", null]},
            {cells: ["Total", {value: 2246.5, format: money}], strong: true},
        ]);
        const book = await readBack(await buildTablesWorkbook(COVER, [sheet]));
        const ws = book.getWorksheet("Spending");
        if (ws === undefined) throw new Error("no sheet");
        expect([ws.getCell("A1").value, ws.getCell("B1").value]).toEqual(["Account", "Dec 2026"]);
        expect(ws.getCell("A1").font?.bold).toBe(true);
        expect(ws.getCell("B2").value).toBe(1234.5);
        expect(ws.getCell("B2").numFmt).toBe('"$"#,##0.00');
        expect(ws.getCell("A3").alignment?.indent).toBe(1);
        expect(ws.getCell("A2").alignment?.indent).toBeUndefined();
        expect(ws.getCell("B4").value).toBe(12);
        expect(typeof ws.getCell("B4").value).toBe("number");
        expect(ws.getCell("B5").value).toBeNull();
        expect(ws.getCell("A6").font?.bold).toBe(true);
        expect(ws.getCell("B6").font?.bold).toBe(true);
        expect(ws.getCell("A2").font?.bold).not.toBe(true);
    });

    it("never writes a number format a commodity could break out of", async () => {
        const hostile = ['"#,##0;[Red]@', "#,##0;@", '#,##0 "a";"b"', "[$-409]#,##0", "@", "#,##0_)*x"];
        const safe = numberFormat('EVIL";[Red]@', 2, 2);
        expect(safe).toBe("#,##0.00");
        const rows = [...hostile, safe, numberFormat("AAPL", 3, 8)].map((format, i) => ({
            cells: [`r${i}`, {value: 1, format}] as TableSheet["rows"][number]["cells"],
        }));
        const book = await readBack(await buildTablesWorkbook(COVER, [table("Formats", rows)]));
        const ws = book.getWorksheet("Formats");
        if (ws === undefined) throw new Error("no sheet");
        const formats = rows.map((_, i) => ws.getCell(2 + i, 2).numFmt);
        expect(formats.slice(0, hostile.length).every((f) => f === undefined || f === "General")).toBe(true);
        expect(formats.slice(hostile.length)).toEqual(["#,##0.00", '#,##0.000 "AAPL"']);
        expect(rows.every((_, i) => ws.getCell(2 + i, 2).value === 1)).toBe(true);
    });
});
