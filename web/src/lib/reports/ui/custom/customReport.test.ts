import {describe, expect, it} from "vitest";
import {ApiShapeError} from "#lib/api/client.js";
import {
    customWorkbook,
    decodeBrowsedReport,
    decodeChosen,
    decodeCustomReport,
    decodeReportBlock,
    decodeReportBlocks,
    decodeReportList,
    drawsTitle,
    type ShownReport,
} from "./customReport";

const BLOCK = {
    title: "Rent & rates",
    svg: '<svg class="lr lr-live"><title id="t">Rent &amp; rates</title></svg>',
    html: null,
    htmlFirst: false,
    alt: "Bar chart",
    grid: {
        header: ["Account", "2026-01"],
        rows: [
            {cells: [{text: "rent"}, {text: "$1,200.00", quantity: "1200", commodity: "$", precision: 2}], strong: false, depth: 1},
            {cells: [{text: "Total"}, {text: ""}], strong: true, depth: null},
        ],
    },
    warnings: ["line 4: Bar has no option `colour`"],
    notes: [],
    problem: null,
};

const SHOWN = {report: "House", file: "reports/house.md", title: "Rent & rates", journals: null, notice: null, problem: null, block: BLOCK};

describe("UNIT customReport decoders", () => {
    it("reads what the tab shows, and nothing chosen yet", () => {
        const answer = decodeCustomReport({canBrowse: true, canOpen: false, shown: SHOWN});
        expect(answer.canBrowse).toBe(true);
        expect(answer.shown?.block?.grid?.rows[0].cells[1]).toEqual({text: "$1,200.00", quantity: "1200", commodity: "$", precision: 2});
        expect(answer.shown?.journals).toBeNull();
        expect(decodeCustomReport({canBrowse: false, canOpen: false, shown: null}).shown).toBeNull();
    });

    it("reads a report of other books that has a problem", () => {
        const shown = {...SHOWN, journals: ["club/club.journal"], problem: {kind: "changed", message: "That chart has changed."}, block: null};
        const answer = decodeCustomReport({canBrowse: false, canOpen: false, shown});
        expect(answer.shown?.problem).toEqual({kind: "changed", message: "That chart has changed."});
        expect(answer.shown?.journals).toEqual(["club/club.journal"]);
    });

    it("refuses a shape it doesn't know rather than showing a blank", () => {
        expect(() => decodeCustomReport({canBrowse: true})).toThrow(ApiShapeError);
        expect(() => decodeReportBlock({...BLOCK, svg: 3})).toThrow(ApiShapeError);
        expect(() => decodeReportBlock({...BLOCK, problem: {kind: "sulking", message: ""}})).toThrow(ApiShapeError);
    });

    it("reads the chooser's answers", () => {
        const report = {id: "a1", title: "House", file: "reports/house.md"};
        expect(decodeReportList({reports: [report], truncated: false})).toEqual({reports: [report], truncated: false});
        expect(decodeBrowsedReport({report})).toEqual(report);
        expect(decodeBrowsedReport({report: null})).toBeNull();
        expect(decodeReportBlocks({title: "House", blocks: [{index: 0, title: "Rent"}]}).blocks).toEqual([{index: 0, title: "Rent"}]);
        expect(decodeChosen({kept: null})).toBeNull();
        expect(decodeChosen({kept: "ui-prefs.toml is a link"})).toBe("ui-prefs.toml is a link");
    });
});

describe("UNIT customReport titles and export", () => {
    const shown = decodeCustomReport({canBrowse: false, canOpen: false, shown: SHOWN}).shown as ShownReport;

    it("knows when the chart already carries its title", () => {
        const block = decodeReportBlock(BLOCK);
        expect(drawsTitle(block)).toBe(true);
        expect(drawsTitle({...block, title: "Rent"})).toBe(false);
        expect(drawsTitle({...block, svg: null})).toBe(false);
    });

    it("exports the block's own figures as numbers, and says where they are from", () => {
        const workbook = customWorkbook({...shown, journals: ["a.journal", "b.journal"]}, new Date(2026, 11, 30, 9));
        expect(workbook?.filename).toBe("rent-rates.xlsx");
        expect(workbook?.cover.title).toBe("Rent & rates");
        expect(workbook?.cover.rows.slice(0, 2)).toEqual([
            ["Report", "House (reports/house.md)"],
            ["Journals", "a.journal, b.journal"],
        ]);
        expect(workbook?.sheets).toHaveLength(1);
        expect(workbook?.sheets[0].header).toEqual(["Account", "2026-01"]);
        expect(workbook?.sheets[0].rows[0]).toEqual({cells: ["rent", {value: 1200, format: expect.stringContaining("0.00")}], strong: false, depth: 1});
        expect(workbook?.sheets[0].rows[1].cells[1]).toBeNull();
    });

    it("has nothing to export without figures, and names any title's file", () => {
        expect(customWorkbook({...shown, block: null}, new Date())).toBeNull();
        expect(customWorkbook({...shown, title: "—"}, new Date())?.filename).toBe("report.xlsx");
        expect(customWorkbook({...shown, title: "Été 2026"}, new Date())?.filename).toBe("été-2026.xlsx");
    });
});
