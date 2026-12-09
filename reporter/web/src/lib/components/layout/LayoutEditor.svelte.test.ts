// The layout editor, mounted: areas drawn and removed from the keyboard,
// sections following them, an overlap refused, and a template the canvas
// can't draw opening as text. The server's compaction is stubbed.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {flushSync, tick} from "svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import * as layoutApi from "#lib/layout/api.js";
import type {LayoutSource} from "#lib/layout/api.js";
import {LayoutDraft, layoutEditor} from "#lib/layout/store.svelte.js";
import LayoutEditor from "./LayoutEditor.svelte";

vi.mock("#lib/layout/api.js", () => ({
    compactTemplate: vi.fn(() => Promise.resolve({template: '"spending income" / 1fr 1fr', gap: null})),
    fetchLayout: vi.fn(),
    saveLayout: vi.fn(),
    saveRawLayout: vi.fn(),
}));

const SOURCE: LayoutSource = {
    path: "reports/dash.md",
    revision: "r1",
    template: null,
    gap: null,
    layout: null,
    undrawable: null,
    compact: null,
    sections: [
        {index: 0, title: "Spending", source: "heading", blocks: 1, area: null, explicit: null},
        {index: 1, title: "Income", source: "block-title", blocks: 2, area: null, explicit: null},
    ],
};

function mount(source: LayoutSource = SOURCE): LayoutDraft {
    const draft = new LayoutDraft(source);
    layoutEditor.draft = draft;
    render(LayoutEditor, {draft});
    return draft;
}

async function keys(target: HTMLElement, ...presses: (string | [string, "shift"])[]): Promise<void> {
    for (const press of presses) {
        const [key, shift] = typeof press === "string" ? [press, false] : [press[0], true];
        await fireEvent.keyDown(target, {key, shiftKey: shift});
    }
    flushSync();
}

afterEach(() => {
    layoutEditor.draft?.dispose();
    layoutEditor.draft = null;
});

describe("layout editor", () => {
    it("draws two areas by keyboard, naming each after the next section", async () => {
        const draft = mount();
        const canvas = screen.getByTestId("layout-canvas");
        expect(canvas.getAttribute("role")).toBe("grid");
        // Top half: shift+→ five times, shift+↓ once, Enter.
        await keys(canvas, ...Array<[string, "shift"]>(5).fill(["ArrowRight", "shift"]), ["ArrowDown", "shift"], "Enter");
        expect(draft.layout.areas).toEqual([{name: "spending", row: 0, column: 0, rows: 2, columns: 6}]);
        expect(draft.assignment).toEqual(["spending", null]);
        expect(screen.getByTestId("layout-status").textContent).toContain("Added area “spending” for “Spending”");
        // The other half, beside it.
        await keys(
            canvas,
            ...Array<string>(6).fill("ArrowRight"),
            ...Array<[string, "shift"]>(5).fill(["ArrowRight", "shift"]),
            ["ArrowDown", "shift"],
            "Enter"
        );
        expect(draft.layout.areas.map((a) => a.name)).toEqual(["spending", "income"]);
        expect(draft.assignment).toEqual(["spending", "income"]);
        expect(draft.dirty).toBe(true);
        // Both are drawn on the canvas.
        expect(screen.getByTestId("layout-area-spending")).toBeTruthy();
        expect(screen.getByTestId("layout-area-income")).toBeTruthy();
    });

    it("refuses an overlapping area, and Delete removes the one under the cursor", async () => {
        const draft = mount();
        const canvas = screen.getByTestId("layout-canvas");
        await keys(canvas, ["ArrowRight", "shift"], "Enter");
        // The cursor went to the new area's corner; down over it: refused.
        await keys(canvas, ["ArrowDown", "shift"], "Enter");
        expect(draft.layout.areas).toHaveLength(1);
        expect(draft.status).toContain("overlaps “spending”");
        // Escape drops the selection where the cursor is (row 2); up to the area, Delete.
        await keys(canvas, "Escape", "ArrowUp", "Delete");
        expect(draft.layout.areas).toEqual([]);
        expect(draft.assignment).toEqual([null, null]);
    });

    it("Tab goes from area to area, and Enter on one edits its name", async () => {
        const draft = mount();
        const canvas = screen.getByTestId("layout-canvas");
        await keys(canvas, "Enter", "ArrowDown", "ArrowDown", "Enter");
        expect(draft.layout.areas.map((a) => a.name)).toEqual(["spending", "income"]);
        await keys(canvas, "ArrowDown");
        // From the empty row below: shift+Tab back to "income".
        const back = new KeyboardEvent("keydown", {key: "Tab", shiftKey: true, bubbles: true, cancelable: true});
        canvas.dispatchEvent(back);
        flushSync();
        expect(back.defaultPrevented).toBe(true);
        expect((screen.getByTestId("layout-area-name") as HTMLInputElement).value).toBe("income");
        await keys(canvas, "Enter");
        await tick();
        expect(document.activeElement).toBe(screen.getByTestId("layout-area-name"));
    });

    it("opens a template it can't draw as text, with the reason", () => {
        const draft = mount({...SOURCE, template: '"a b" / repeat(2, 1fr)', undrawable: "it uses `repeat()`"});
        expect(draft.mode).toBe("raw");
        expect(screen.getByTestId("layout-undrawable").textContent).toContain("repeat()");
        expect((screen.getByTestId("layout-raw") as HTMLTextAreaElement).value).toBe('"a b" / repeat(2, 1fr)');
    });
});

// "Edit as text" asks for the canvas's compact template there and then (code
// review 2026-12-08, finding 16): never a stale or missing debounced one.
describe("edit as text", () => {
    it("uses the canvas as it is now, before the debounced compaction ran", async () => {
        const draft = new LayoutDraft(SOURCE);
        draft.draw({row: 0, column: 0, rows: 2, columns: 6});
        expect(draft.compact).toBeNull();
        vi.mocked(layoutApi.compactTemplate).mockResolvedValueOnce({template: '"spending" / 1fr', gap: null});
        await draft.editAsText();
        expect(
            vi
                .mocked(layoutApi.compactTemplate)
                .mock.calls.at(-1)?.[0]
                .areas.map((a) => a.name)
        ).toEqual(["spending"]);
        expect(draft.mode).toBe("raw");
        expect(draft.rawTemplate).toBe('"spending" / 1fr');
        draft.dispose();
    });

    it("refuses with the error when the compaction fails on a changed canvas", async () => {
        const draft = new LayoutDraft(SOURCE);
        draft.draw({row: 0, column: 0, rows: 2, columns: 6});
        vi.mocked(layoutApi.compactTemplate).mockRejectedValueOnce(new Error("server gone"));
        await draft.editAsText();
        expect(draft.mode).toBe("canvas");
        expect(draft.compactError).toBe("server gone");
        expect(draft.status).toContain("server gone");
        draft.dispose();
    });

    it("falls back to the file's template when the compaction fails on an unchanged canvas", async () => {
        const layout = {columns: ["1fr"], rows: ["1fr"], areas: [{name: "a", row: 0, column: 0, rows: 1, columns: 1}], gap: null};
        const draft = new LayoutDraft({...SOURCE, template: '"a" / 1fr', layout, compact: null});
        vi.mocked(layoutApi.compactTemplate).mockRejectedValueOnce(new Error("server gone"));
        await draft.editAsText();
        expect(draft.mode).toBe("raw");
        expect(draft.rawTemplate).toBe('"a" / 1fr');
        draft.dispose();
    });
});
