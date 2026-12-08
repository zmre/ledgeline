import {describe, expect, it} from "vitest";
import {
    addArea,
    assign,
    canvasKey,
    moveRect,
    reshapeArea,
    resizeTo,
    colourSlot,
    cssTemplate,
    cycleArea,
    defaultLayout,
    initialAssignment,
    isAreaName,
    isDashboardPreset,
    nameForNewArea,
    normalizeGap,
    normalizeTrack,
    pruneAssignment,
    rectFrom,
    removeArea,
    renameArea,
    resize,
    sameLayout,
    slug,
    uniqueName,
    type Layout,
    type SectionInfo,
} from "./model";

const section = (index: number, title: string, area: string | null = null): SectionInfo => ({index, title, source: "heading", blocks: 1, area, explicit: null});

function withAreas(...areas: [string, number, number, number, number][]): Layout {
    let layout = defaultLayout();
    for (const [name, row, column, rows, columns] of areas) {
        const next = addArea(layout, {row, column, rows, columns}, name);
        if ("error" in next) throw new Error(next.error);
        layout = next;
    }
    return layout;
}

describe("tracks and gaps", () => {
    it("tidies sizes the server takes and refuses the rest", () => {
        expect(normalizeTrack(" 1FR ")).toBe("1fr");
        expect(normalizeTrack("1.50rem")).toBe("1.5rem");
        expect(normalizeTrack(".5fr")).toBe("0.5fr");
        expect(normalizeTrack("200px")).toBe("200px");
        expect(normalizeTrack("auto")).toBe("auto");
        for (const bad of ["", "fr", "0fr", "1.2345fr", "50%", "minmax(1fr, 2fr)", "1em", "-1fr", "1e3px"]) expect(normalizeTrack(bad), bad).toBeNull();
    });

    it("reads gaps as one or two lengths", () => {
        expect(normalizeGap("")).toBeNull();
        expect(normalizeGap("1rem")).toBe("1rem");
        expect(normalizeGap("1rem 1rem")).toBe("1rem");
        expect(normalizeGap("0 12px")).toBe("0 12px");
        expect(normalizeGap("2%")).toBe("2%");
        for (const bad of ["px", "1rem 2rem 3rem", "calc(1rem)", "1rem;", "big"]) expect(normalizeGap(bad), bad).toBeUndefined();
    });
});

describe("drawing", () => {
    it("snaps two corners to their rectangle", () => {
        expect(rectFrom({row: 3, column: 5}, {row: 1, column: 2})).toEqual({row: 1, column: 2, rows: 3, columns: 4});
    });

    it("refuses an area that would overlap another, and keeps areas in first-appearance order", () => {
        const layout = withAreas(["b", 2, 0, 1, 12], ["a", 0, 0, 2, 6]);
        expect(layout.areas.map((a) => a.name)).toEqual(["a", "b"]);
        const clash = addArea(layout, {row: 1, column: 4, rows: 2, columns: 2}, "c");
        expect(clash).toEqual({error: "That overlaps “a”: areas can't share cells."});
        expect(addArea(layout, {row: 0, column: 6, rows: 1, columns: 1}, "a")).toEqual({error: "There is already an area “a”."});
        expect(removeArea(layout, "a").areas.map((a) => a.name)).toEqual(["b"]);
    });

    it("clips areas when the grid shrinks and drops ones left outside", () => {
        const layout = withAreas(["a", 0, 0, 1, 8], ["b", 0, 9, 4, 3]);
        const {layout: narrow, removed} = resize(layout, "columns", 6);
        expect(narrow.columns).toHaveLength(6);
        expect(narrow.areas).toEqual([{name: "a", row: 0, column: 0, rows: 1, columns: 6}]);
        expect(removed).toEqual(["b"]);
        const {layout: short} = resize(layout, "rows", 2);
        expect(short.areas.find((a) => a.name === "b")?.rows).toBe(2);
        expect(resize(layout, "rows", 40).layout.rows).toHaveLength(12);
        expect(resize(layout, "columns", 0).layout.columns).toEqual(["1fr"]);
    });
});

describe("names", () => {
    it("follows MBR's area-name rule, less CSS keywords", () => {
        for (const ok of ["kpi", "Main-chart", "a_1", "-x"]) expect(isAreaName(ok), ok).toBe(true);
        for (const bad of ["", "1a", "--x", "-1", "a b", "a;b", "auto", "SPAN", "none"]) expect(isAreaName(bad), bad).toBe(false);
    });

    it("slugs titles into names", () => {
        expect(slug("Spending by month")).toBe("spending-by-month");
        expect(slug("Café & Crème — 2026")).toBe("cafe-creme-2026");
        expect(slug("2026 totals")).toBe("s-2026-totals");
        expect(slug("bal expenses -M --depth=2 -b 2026-01")).toBe("bal-expenses-m-depth-2-b");
        expect(slug("!!!")).toBe("area");
        expect(slug("Auto")).toBe("auto-area");
        for (const title of ["x", "Hello world", "9", "—", "auto"]) expect(isAreaName(slug(title)), title).toBe(true);
        expect(uniqueName("kpi", ["kpi", "kpi-2"])).toBe("kpi-3");
    });

    it("renames an area and its section's assignment", () => {
        const layout = withAreas(["a", 0, 0, 1, 1]);
        const renamed = renameArea(layout, ["a", null], "a", "head");
        expect(renamed).toEqual({layout: {...layout, areas: [{...layout.areas[0], name: "head"}]}, assignment: ["head", null]});
        expect(renameArea(layout, ["a"], "a", "auto")).toHaveProperty("error");
    });
});

describe("sections", () => {
    const sections = [section(0, "Spending"), section(1, "Income"), section(2, "Notes")];

    it("names a new area after the first section without one, and assigns it", () => {
        const layout = withAreas(["spending", 0, 0, 1, 6]);
        expect(nameForNewArea(layout, ["spending", null, null], sections)).toEqual({name: "income", section: 1});
        expect(nameForNewArea(layout, ["spending", "x", "y"], sections)).toEqual({name: "area-2", section: null});
        // A taken slug gets a number.
        const clash = withAreas(["income", 0, 0, 1, 6]);
        expect(nameForNewArea(clash, [null, null, null], [section(0, "Income")])).toEqual({name: "income-2", section: 0});
    });

    it("gives each area one section", () => {
        expect(assign(["a", "b", null], 2, "a")).toEqual([null, "b", "a"]);
        expect(assign(["a", "b", null], 0, null)).toEqual([null, "b", null]);
    });

    it("starts from what MBR gives each section, dropping areas the layout lacks", () => {
        const layout = withAreas(["a", 0, 0, 1, 1]);
        expect(initialAssignment(layout, [section(0, "x", "a"), section(1, "y", "gone")])).toEqual(["a", null]);
        expect(pruneAssignment(layout, ["a", "gone"])).toEqual(["a", null]);
    });
});

describe("keyboard", () => {
    const layout = withAreas(["a", 0, 0, 2, 2], ["b", 0, 4, 1, 1], ["c", 3, 0, 1, 12]);
    const at = (row: number, column: number) => ({cursor: {row, column}, anchor: {row, column}});

    it("moves with arrows, extends with shift, and stays on the canvas", () => {
        expect(canvasKey(layout, at(0, 0), "ArrowUp", false)).toEqual({kind: "move", cursor: at(0, 0)});
        expect(canvasKey(layout, at(5, 5), "ArrowRight", false)).toEqual({kind: "move", cursor: at(5, 6)});
        expect(canvasKey(layout, at(5, 5), "ArrowDown", true)).toEqual({kind: "move", cursor: {cursor: {row: 6, column: 5}, anchor: {row: 5, column: 5}}});
        expect(canvasKey(layout, at(11, 11), "ArrowDown", false)).toEqual({kind: "move", cursor: at(11, 11)});
    });

    it("commits a selection, edits or deletes the area under the cursor, collapses on Escape", () => {
        const marked = {cursor: {row: 6, column: 8}, anchor: {row: 5, column: 5}};
        expect(canvasKey(layout, marked, "Enter", false)).toEqual({kind: "commit", rect: {row: 5, column: 5, rows: 2, columns: 4}});
        expect(canvasKey(layout, at(1, 1), "Enter", false)).toEqual({kind: "edit", area: layout.areas[0]});
        expect(canvasKey(layout, at(7, 7), "Enter", false)).toEqual({kind: "commit", rect: {row: 7, column: 7, rows: 1, columns: 1}});
        expect(canvasKey(layout, at(0, 4), "Delete", false)).toEqual({kind: "delete", area: layout.areas[1]});
        expect(canvasKey(layout, at(9, 9), "Backspace", false)).toBeNull();
        expect(canvasKey(layout, marked, "Escape", false)).toEqual({kind: "collapse", cursor: {cursor: marked.cursor, anchor: marked.cursor}});
        expect(canvasKey(layout, at(1, 1), "Escape", false)).toBeNull();
        expect(canvasKey(layout, at(1, 1), "x", false)).toBeNull();
    });

    it("moves the area under the cursor with alt+arrows and resizes it with alt+shift+arrows", () => {
        const a = layout.areas[0];
        expect(canvasKey(layout, at(1, 1), "ArrowRight", false, true)).toEqual({kind: "reshape", area: a, rect: {row: 0, column: 1, rows: 2, columns: 2}});
        // Kept inside the grid.
        expect(canvasKey(layout, at(1, 1), "ArrowUp", false, true)).toEqual({kind: "reshape", area: a, rect: {row: 0, column: 0, rows: 2, columns: 2}});
        expect(canvasKey(layout, at(1, 1), "ArrowRight", true, true)).toEqual({kind: "reshape", area: a, rect: {row: 0, column: 0, rows: 2, columns: 3}});
        expect(canvasKey(layout, at(1, 1), "ArrowUp", true, true)).toEqual({kind: "reshape", area: a, rect: {row: 0, column: 0, rows: 1, columns: 2}});
        // Never below one cell.
        const b = layout.areas[1];
        expect(canvasKey(layout, at(0, 4), "ArrowLeft", true, true)).toEqual({kind: "reshape", area: b, rect: {row: 0, column: 4, rows: 1, columns: 1}});
        // Nothing to move on an empty cell.
        expect(canvasKey(layout, at(7, 7), "ArrowRight", false, true)).toBeNull();
    });

    it("cycles areas in first-appearance order with Tab, and lets go past either end", () => {
        expect(cycleArea(layout, {row: 0, column: 0}, false)?.name).toBe("b");
        expect(cycleArea(layout, {row: 0, column: 4}, false)?.name).toBe("c");
        expect(cycleArea(layout, {row: 3, column: 5}, false)).toBeNull();
        expect(cycleArea(layout, {row: 3, column: 5}, true)?.name).toBe("b");
        expect(cycleArea(layout, {row: 0, column: 0}, true)).toBeNull();
        expect(cycleArea(layout, {row: 2, column: 2}, false)?.name).toBe("c");
        expect(cycleArea(defaultLayout(), {row: 0, column: 0}, false)).toBeNull();
    });
});

describe("preview and odds and ends", () => {
    it("writes an uncompacted template CSS can lay out", () => {
        let layout: Layout = {columns: ["1fr", "200px"], rows: ["auto", "3rem"], areas: [], gap: null};
        const next = addArea(layout, {row: 0, column: 0, rows: 1, columns: 2}, "top");
        if ("error" in next) throw new Error(next.error);
        layout = next;
        expect(cssTemplate(layout)).toBe('"top top" ". ." 3rem / 1fr 200px');
    });

    it("colours areas by their order and compares layouts by content", () => {
        const layout = withAreas(["b", 1, 0, 1, 1], ["a", 0, 0, 1, 1]);
        expect(colourSlot(layout, "a")).toBe(0);
        expect(colourSlot(layout, "b")).toBe(1);
        expect(sameLayout(layout, {...layout, areas: [...layout.areas].reverse()})).toBe(true);
        expect(sameLayout(layout, {...layout, gap: "1rem"})).toBe(false);
    });

    it("knows the dashboard presets by their grid", () => {
        const presets = [
            {id: "document", grid: null},
            {id: "kpi-row", grid: '"k1 k2 k3" "main main side" / 1fr 1fr 1fr'},
        ];
        expect(isDashboardPreset(presets, "kpi-row")).toBe(true);
        expect(isDashboardPreset(presets, "document")).toBe(false);
        expect(isDashboardPreset(presets, "nope")).toBe(false);
    });
});

describe("reshaping", () => {
    const layout = withAreas(["a", 0, 0, 2, 2], ["b", 0, 4, 1, 1]);

    it("moves or resizes an area, refusing overlaps and the grid's edge", () => {
        const moved = reshapeArea(layout, "a", {row: 3, column: 3, rows: 1, columns: 1});
        expect("error" in moved).toBe(false);
        if (!("error" in moved)) expect(moved.areas.find((x) => x.name === "a")).toEqual({name: "a", row: 3, column: 3, rows: 1, columns: 1});
        // It may cover its own old cells.
        expect("error" in reshapeArea(layout, "a", {row: 0, column: 0, rows: 3, columns: 3})).toBe(false);
        expect(reshapeArea(layout, "a", {row: 0, column: 0, rows: 1, columns: 5})).toEqual({error: "That overlaps “b”: areas can't share cells."});
        expect(reshapeArea(layout, "a", {row: 11, column: 0, rows: 2, columns: 1})).toEqual({error: "That goes outside the grid."});
    });

    it("drags an edge or corner, keeping the opposite edges, never below one cell", () => {
        const rect = {row: 2, column: 2, rows: 2, columns: 2};
        const none = {top: false, bottom: false, left: false, right: false};
        expect(resizeTo(rect, {...none, right: true}, {row: 0, column: 6})).toEqual({row: 2, column: 2, rows: 2, columns: 5});
        expect(resizeTo(rect, {...none, top: true, left: true}, {row: 0, column: 0})).toEqual({row: 0, column: 0, rows: 4, columns: 4});
        expect(resizeTo(rect, {...none, bottom: true}, {row: 0, column: 0})).toEqual({row: 2, column: 2, rows: 1, columns: 2});
    });

    it("moves a rectangle but keeps it on the grid", () => {
        expect(moveRect(layout, {row: 0, column: 0, rows: 2, columns: 2}, 20, -3)).toEqual({row: 10, column: 0, rows: 2, columns: 2});
    });
});
