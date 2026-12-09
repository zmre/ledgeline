import {describe, expect, it} from "vitest";
import {blockSheets, cellValue, coverSheet, workbookName} from "./excel";
import type {BlockResult} from "./types";

const block = (over: Partial<BlockResult>): BlockResult => ({
    id: "lr-1",
    ordinal: 0,
    generation: "g",
    svg: null,
    html: null,
    alt: "",
    table: {title: "Spending"},
    grid: {
        header: ["Account", "Total"],
        rows: [{cells: [{text: "food"}, {text: "$12.50", quantity: "12.50", commodity: "$", precision: 2}], strong: false, depth: 0}],
    },
    warnings: [],
    command: null,
    native: false,
    error: null,
    ...over,
});

describe("excel", () => {
    it("writes amounts as formatted numbers and text as text", () => {
        expect(cellValue({text: "food"})).toBe("food");
        expect(cellValue({text: ""})).toBeNull();
        const amount = cellValue({text: "$12.50", quantity: "12.50", commodity: "$", precision: 2});
        expect(amount).toMatchObject({value: 12.5});
        expect(cellValue({text: "x", quantity: "NaNish"})).toBe("x");
    });

    it("makes one sheet per block with a grid", () => {
        const sheets = blockSheets([block({}), block({id: "lr-2", grid: null, error: "boom"})]);
        expect(sheets).toHaveLength(1);
        expect(sheets[0].name).toBe("Spending");
        expect(sheets[0].rows[0].cells[1]).toMatchObject({value: 12.5});
    });

    it("names a sheet after the block (its title, heading or command), never its id", () => {
        expect(blockSheets([block({title: "Monthly spending", table: {}})])[0].name).toBe("Monthly spending");
        expect(blockSheets([block({table: {}, ordinal: 2})])[0].name).toBe("Block 3");
    });

    it("notes failed blocks on the cover", () => {
        const cover = coverSheet(
            {path: "r/health.md", title: "Health", blocks: [block({id: "lr-2", grid: null, error: "boom"})], notice: null, problems: []},
            ["all.journal"],
            "now"
        );
        expect(cover.title).toBe("Health");
        expect(cover.rows.some(([k, v]) => k === "Spending" && v.includes("boom"))).toBe(true);
        expect(workbookName("r/health.md")).toBe("health.xlsx");
    });
});
