// The layout editor's state: leaving the text for the canvas, and opening
// on a dashboard that was just created.
import {beforeEach, describe, expect, it, vi} from "vitest";
import {deferred} from "#ui/testing/deferred.js";
import type {Saved} from "../editor/types.js";
import * as api from "./api.js";
import {defaultLayout} from "./model.js";
import {LayoutDraft, LayoutStore} from "./store.svelte.js";

const shown = vi.hoisted(() => ({path: "old.md" as string | null, view: "dashboard", say: vi.fn(), loadDetail: vi.fn(() => Promise.resolve())}));
vi.mock("./api.js", () => ({
    saveLayout: vi.fn(),
    saveRawLayout: vi.fn(),
    fetchLayout: vi.fn(() => new Promise(() => {})),
    compactTemplate: vi.fn(() => Promise.resolve({template: "a b"})),
}));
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

describe("changes made while the layout saves", () => {
    const written: Saved = {path: "r.md", id: null, revision: "r2", snapshotsRemoved: [], unused: [], snapshot: null};
    const opened = (): {store: LayoutStore; draft: LayoutDraft} => {
        const store = new LayoutStore();
        const draft = new LayoutDraft(source(null));
        store.draft = draft;
        return {store, draft};
    };

    it("stay in the canvas, and the next save goes over the revision just written", async () => {
        const {store, draft} = opened();
        const first = deferred<Saved>();
        vi.mocked(api.saveLayout).mockReset().mockReturnValueOnce(first.promise).mockResolvedValue(written);
        const now = {...source(null), template: "c d", revision: "r2"};
        vi.mocked(api.fetchLayout).mockResolvedValueOnce(now);
        draft.setLayout({...draft.layout, gap: "1rem"});
        const done = store.save();
        draft.setLayout({...draft.layout, gap: "2rem"});
        first.resolve(written);
        await done;
        expect(store.draft).toBe(draft);
        expect(draft).toMatchObject({dirty: true, saving: false, revision: "r2", started: now});
        await store.save();
        expect(vi.mocked(api.saveLayout).mock.calls[1]).toMatchObject(["r.md", "r2", {gap: "2rem"}, []]);
        expect(store.draft).toBeNull();
    });

    it("stay in the text", async () => {
        const {store, draft} = opened();
        await draft.editAsText();
        const first = deferred<Saved>();
        vi.mocked(api.saveRawLayout).mockReset().mockReturnValueOnce(first.promise);
        vi.mocked(api.fetchLayout).mockRejectedValueOnce(new Error("no"));
        draft.rawTemplate = "one";
        const done = store.save();
        draft.rawTemplate = "one two";
        first.resolve(written);
        await done;
        expect(store.draft).toBe(draft);
        expect(draft).toMatchObject({mode: "raw", rawTemplate: "one two", dirty: true, revision: "r2"});
        draft.rawTemplate = "one";
        expect(draft.dirty).toBe(false);
    });

    it("close it when there are none", async () => {
        const {store} = opened();
        vi.mocked(api.saveLayout).mockReset().mockResolvedValue(written);
        await store.save();
        expect(store.draft).toBeNull();
    });
});
