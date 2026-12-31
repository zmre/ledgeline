import {describe, expect, it} from "vitest";
import {ApiShapeError} from "#lib/api/client.js";
import {decodeBrowsedReport, decodeChosen, decodeCustomReport, decodeReportBlock, decodeReportBlocks, decodeReportList, drawsTitle} from "./customReport";

const BLOCK = {
    title: "Rent & rates",
    svg: '<svg class="lr lr-live"><title id="t">Rent &amp; rates</title></svg>',
    html: null,
    htmlFirst: false,
    alt: "Bar chart",
    hasTable: true,
    inExcel: true,
    warnings: ["line 4: Bar has no option `colour`"],
    notes: [],
    problem: null,
};

const SHOWN = {report: "House", file: "reports/house.md", title: "Rent & rates", journals: null, notice: null, includeChart: true, problem: null, block: BLOCK};

describe("UNIT customReport decoders", () => {
    it("reads what the tab shows, and nothing chosen yet", () => {
        const answer = decodeCustomReport({canBrowse: true, canOpen: false, shown: SHOWN});
        expect(answer.canBrowse).toBe(true);
        expect(answer.shown?.block).toMatchObject({hasTable: true, inExcel: true});
        expect(answer.shown?.includeChart).toBe(true);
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

describe("UNIT customReport titles", () => {
    it("knows when the chart already carries its title", () => {
        const block = decodeReportBlock(BLOCK);
        expect(drawsTitle(block)).toBe(true);
        expect(drawsTitle({...block, title: "Rent"})).toBe(false);
        expect(drawsTitle({...block, svg: null})).toBe(false);
    });
});
