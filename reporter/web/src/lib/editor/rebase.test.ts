// Saves after the file changed on disk (decisions 2026-12-09, item 2): the
// predicates and the one-retry rebase, then the stores' rebase-or-conflict.
import {ConflictError} from "#ui/api/client.js";
import {beforeEach, describe, expect, it, vi} from "vitest";
import * as api from "./api.js";
import {BlockDraft, EditorStore} from "./editor.svelte.js";
import {blockUnchanged, SaveConflict, saveRebasing, textUnchanged} from "./rebase.js";
import type {EditorBlock, ReportSource, Saved} from "./types.js";

vi.mock("./api.js", () => ({
    inspect: vi.fn(),
    buildSource: vi.fn(),
    preview: vi.fn(() => new Promise(() => {})),
    thumbnails: vi.fn(),
    fetchSource: vi.fn(),
    saveBlock: vi.fn(),
    addBlock: vi.fn(),
    saveSource: vi.fn(),
}));

const block = (id: string, body: string): EditorBlock => ({id, ordinal: 0, section: 0, line: 1, body, nested: false, snapshot: false});
const source = (revision: string, blocks: EditorBlock[], text = "text"): ReportSource => ({
    path: "r.md",
    text,
    revision,
    blocks,
    sections: 1,
    gridTemplate: null,
    style: null,
});
const saved = (): Saved => ({path: "r.md", id: "lr-new", revision: "r3", snapshotsRemoved: [], unused: [], snapshot: null});

describe("what still matches on disk", () => {
    it("an edited block must still be there with the body the draft started from", () => {
        const start = {id: "lr-1", after: null, original: "bal\n"};
        expect(blockUnchanged(start, source("r2", [block("lr-0", "x\n"), block("lr-1", "bal\n")]))).toBe(true);
        expect(blockUnchanged(start, source("r2", [block("lr-1", "bal -M\n")]))).toBe(false);
        expect(blockUnchanged(start, source("r2", [block("lr-2", "bal\n")]))).toBe(false);
        expect(blockUnchanged(start, source("r2", [{...block("lr-1", "bal\n"), nested: true}]))).toBe(false);
    });

    it("a new block needs only its anchor", () => {
        expect(blockUnchanged({id: null, after: null, original: ""}, source("r2", []))).toBe(true);
        expect(blockUnchanged({id: null, after: "lr-1", original: ""}, source("r2", [block("lr-1", "x\n")]))).toBe(true);
        expect(blockUnchanged({id: null, after: "lr-1", original: ""}, source("r2", []))).toBe(false);
    });

    it("the source view needs the whole text", () => {
        expect(textUnchanged("a\n", source("r2", [], "a\n"))).toBe(true);
        expect(textUnchanged("a\n", source("r2", [], "b\n"))).toBe(false);
    });
});

describe("saveRebasing", () => {
    it("saves straight through without a conflict", async () => {
        const save = vi.fn(() => Promise.resolve("ok"));
        const reread = vi.fn();
        await expect(saveRebasing("r1", save, reread, () => true)).resolves.toEqual({saved: "ok", revision: "r1"});
        expect(reread).not.toHaveBeenCalled();
    });

    it("re-reads after a 409 and saves once more over the new revision when unchanged", async () => {
        const save = vi.fn((revision: string) => (revision === "r1" ? Promise.reject(new ConflictError("changed")) : Promise.resolve("ok")));
        await expect(
            saveRebasing(
                "r1",
                save,
                () => Promise.resolve({revision: "r2"}),
                () => true
            )
        ).resolves.toEqual({saved: "ok", revision: "r2"});
        expect(save.mock.calls).toEqual([["r1"], ["r2"]]);
    });

    it("is a conflict when the part being edited changed", async () => {
        const save = vi.fn(() => Promise.reject(new ConflictError("changed")));
        await expect(
            saveRebasing(
                "r1",
                save,
                () => Promise.resolve({revision: "r2"}),
                () => false
            )
        ).rejects.toBeInstanceOf(SaveConflict);
        expect(save).toHaveBeenCalledTimes(1);
    });

    it("retries only once", async () => {
        const save = vi.fn(() => Promise.reject(new ConflictError("changed")));
        await expect(
            saveRebasing(
                "r1",
                save,
                () => Promise.resolve({revision: "r2"}),
                () => true
            )
        ).rejects.toBeInstanceOf(SaveConflict);
        expect(save).toHaveBeenCalledTimes(2);
    });

    it("passes other failures through", async () => {
        const save = vi.fn(() => Promise.reject(new Error("refused")));
        await expect(
            saveRebasing(
                "r1",
                save,
                () => Promise.resolve({revision: "r2"}),
                () => true
            )
        ).rejects.toThrow("refused");
    });
});

describe("the block drawer and the source view", () => {
    let store: EditorStore;
    beforeEach(() => {
        vi.mocked(api.fetchSource).mockReset();
        vi.mocked(api.saveBlock).mockReset();
        vi.mocked(api.saveSource).mockReset();
        store = new EditorStore();
    });

    it("rebases a block save when another part of the file changed", async () => {
        const draft = new BlockDraft("r.md", "lr-1", null, "r1", "bal\n");
        draft.source = "bal -M";
        store.draft = draft;
        vi.mocked(api.saveBlock).mockImplementation((_p, _id, _body, revision) =>
            revision === "r1" ? Promise.reject(new ConflictError("changed")) : Promise.resolve(saved())
        );
        vi.mocked(api.fetchSource).mockResolvedValue(source("r2", [block("lr-0", "new\n"), block("lr-1", "bal\n")]));
        await store.saveDraft();
        expect(store.draft).toBeNull();
        expect(vi.mocked(api.saveBlock).mock.calls.map((c) => c[3])).toEqual(["r1", "r2"]);
        draft.dispose();
    });

    it("shows the conflict when the block itself changed", async () => {
        const draft = new BlockDraft("r.md", "lr-1", null, "r1", "bal\n");
        store.draft = draft;
        vi.mocked(api.saveBlock).mockRejectedValue(new ConflictError("changed"));
        vi.mocked(api.fetchSource).mockResolvedValue(source("r2", [block("lr-9", "bal -Y\n")]));
        await store.saveDraft();
        expect(store.draft).toBe(draft);
        expect(draft.conflict).toContain("changed on disk");
        expect(draft.saveError).toBeNull();
        expect(api.saveBlock).toHaveBeenCalledTimes(1);
        draft.dispose();
    });

    it("the source view rebases only over an unchanged text", async () => {
        const open = (): void => {
            store.sourceView = {
                path: "r.md",
                text: "mine\n",
                revision: "r1",
                original: "a\n",
                error: null,
                conflict: null,
                saving: false,
                confirmDiscard: false,
            };
        };
        vi.mocked(api.saveSource).mockImplementation((_p, _t, revision) =>
            revision === "r1" ? Promise.reject(new ConflictError("changed")) : Promise.resolve(saved())
        );
        open();
        vi.mocked(api.fetchSource).mockResolvedValue(source("r2", [], "a\n"));
        await store.saveSourceView();
        expect(store.sourceView).toBeNull();

        open();
        vi.mocked(api.fetchSource).mockResolvedValue(source("r3", [], "someone else's\n"));
        await store.saveSourceView();
        expect(store.sourceView?.conflict).toContain("changed on disk");
        expect(store.sourceView?.text).toBe("mine\n");
    });

    it("Copy my text puts the draft on the clipboard", async () => {
        const writeText = vi.fn(() => Promise.resolve());
        vi.stubGlobal("navigator", {clipboard: {writeText}});
        store.sourceView = {path: "r.md", text: "mine\n", revision: "r1", original: "a\n", error: null, conflict: "x", saving: false, confirmDiscard: false};
        await store.copySource();
        expect(writeText).toHaveBeenCalledWith("mine\n");
        vi.unstubAllGlobals();
    });
});
