// The layout editor's state: leaving the text for the canvas, and opening
// on a dashboard that was just created.
import {beforeEach, describe, expect, it, vi} from "vitest";
import * as api from "./api.js";
import {defaultLayout} from "./model.js";
import {LayoutDraft, LayoutStore} from "./store.svelte.js";

const shown = vi.hoisted(() => ({path: "old.md" as string | null}));
vi.mock("./api.js", () => ({fetchLayout: vi.fn(() => new Promise(() => {})), compactTemplate: vi.fn(() => Promise.resolve({template: "a b"}))}));
vi.mock("../app.svelte.js", () => ({app: shown}));

const source = (undrawable: string | null): api.LayoutSource => ({
    path: "r.md",
    revision: "r1",
    template: "a b",
    gap: null,
    layout: undrawable === null ? defaultLayout() : null,
    compact: null,
    undrawable,
    sections: [],
});

describe("leaving the text", () => {
    it("asks before it drops changed text, then shows the canvas as it was", async () => {
        const draft = new LayoutDraft(source(null));
        await draft.editAsText();
        draft.rawTemplate = "a a";
        draft.requestCanvas();
        expect(draft).toMatchObject({mode: "raw", confirmCanvas: true, rawTemplate: "a a"});
        draft.requestCanvas();
        expect(draft).toMatchObject({mode: "canvas", confirmCanvas: false});
        expect(draft.status).not.toContain("new 12 × 12");
    });

    it("goes straight back when the text wasn't touched", async () => {
        const draft = new LayoutDraft(source(null));
        await draft.editAsText();
        draft.requestCanvas();
        expect(draft).toMatchObject({mode: "canvas", confirmCanvas: false});
    });

    it("announces a new canvas only for a template that can't be drawn", () => {
        const draft = new LayoutDraft(source("it uses repeat()"));
        draft.requestCanvas();
        expect(draft.mode).toBe("canvas");
        expect(draft.status).toContain("A new 12 × 12 canvas");
    });
});

describe("a dashboard just created", () => {
    beforeEach(() => {
        shown.path = "old.md";
        vi.mocked(api.fetchLayout).mockClear();
    });

    it("opens the editor on that report only", () => {
        const store = new LayoutStore();
        store.openAfterCreate("new.md");
        shown.path = "other.md";
        store.onLoaded("other.md");
        expect(api.fetchLayout).not.toHaveBeenCalled();
        shown.path = "new.md";
        store.onLoaded("new.md");
        expect(api.fetchLayout).toHaveBeenCalledWith("new.md");
    });
});
