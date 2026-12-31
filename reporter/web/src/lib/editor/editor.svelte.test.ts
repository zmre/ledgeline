// The block draft's builder ⇄ source round trips: a late reply never
// overwrites a newer edit.
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import * as api from "./api.js";
import {unsavedNow} from "#ui/lockedBooks/unsaved.js";
import {BlockDraft, editor} from "./editor.svelte.js";
import type {Built, Inspected, SourceForm, Thumbnails} from "./types.js";

vi.mock("./api.js", () => ({inspect: vi.fn(), buildSource: vi.fn(), preview: vi.fn(() => new Promise(() => {})), thumbnails: vi.fn()}));

interface Deferred<T> {
    promise: Promise<T>;
    resolve: (value: T) => void;
}

function deferred<T>(): Deferred<T> {
    let resolve!: (value: T) => void;
    const promise = new Promise<T>((r) => (resolve = r));
    return {promise, resolve};
}

const form = (command: string): SourceForm => ({
    command,
    accounts: [],
    filters: [],
    begin: null,
    end: null,
    period: null,
    interval: null,
    pivot: null,
    depth: null,
    valuation: null,
    valuationArg: null,
    budget: false,
    budgetArg: null,
    count: false,
    historical: false,
    by: null,
    buckets: null,
    detail: false,
    other: [],
    argsFiles: [],
});

const inspected = (command: string): Inspected => ({source: command, displays: [], warnings: [], form: form(command), error: null, id: "lr-1"});

let draft: BlockDraft;
beforeEach(() => {
    vi.useFakeTimers();
    vi.mocked(api.buildSource).mockReset();
    vi.mocked(api.inspect).mockReset();
    draft = new BlockDraft("r.md", "lr-1", null, "rev", "bal");
});
afterEach(() => {
    draft.dispose();
    vi.useRealTimers();
});

describe("block draft round trips", () => {
    it("drops a build that finishes after a newer build", async () => {
        const first = deferred<Built>();
        const second = deferred<Built>();
        vi.mocked(api.buildSource).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
        const a = draft.applyForm(form("bal"));
        const b = draft.applyForm(form("is"));
        second.resolve({source: "is", error: null});
        await b;
        first.resolve({source: "bal", error: null});
        await a;
        expect(draft.source).toBe("is");
        expect(draft.form?.command).toBe("is");
    });

    it("drops a build that finishes after the source was typed", async () => {
        const build = deferred<Built>();
        vi.mocked(api.buildSource).mockReturnValueOnce(build.promise);
        vi.mocked(api.inspect).mockResolvedValue(inspected("typed"));
        const a = draft.applyForm(form("bal"));
        draft.setSource("typed");
        build.resolve({source: "bal", error: null});
        await a;
        expect(draft.source).toBe("typed");
    });

    it("drops a source read that finishes after a builder edit", async () => {
        const read = deferred<Inspected>();
        vi.mocked(api.inspect).mockReturnValueOnce(read.promise);
        vi.mocked(api.buildSource).mockResolvedValueOnce({source: "is", error: null});
        draft.setSource("bal");
        await vi.advanceTimersByTimeAsync(400);
        expect(api.inspect).toHaveBeenCalledOnce();
        await draft.applyForm(form("is"));
        read.resolve(inspected("bal"));
        await vi.advanceTimersByTimeAsync(0);
        expect(draft.form?.command).toBe("is");
        expect(draft.source).toBe("is");
    });

    it("a builder edit cancels a source read still waiting to start", async () => {
        vi.mocked(api.buildSource).mockResolvedValueOnce({source: "is", error: null});
        draft.setSource("bal");
        await draft.applyForm(form("is"));
        await vi.advanceTimersByTimeAsync(400);
        expect(api.inspect).not.toHaveBeenCalled();
        expect(draft.form?.command).toBe("is");
    });

    it("drops an older source read", async () => {
        const first = deferred<Inspected>();
        const second = deferred<Inspected>();
        vi.mocked(api.inspect).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
        draft.setSource("bal");
        await vi.advanceTimersByTimeAsync(400);
        draft.setSource("is");
        await vi.advanceTimersByTimeAsync(400);
        second.resolve(inspected("is"));
        await vi.advanceTimersByTimeAsync(0);
        first.resolve(inspected("bal"));
        await vi.advanceTimersByTimeAsync(0);
        expect(draft.form?.command).toBe("is");
    });
});

describe("the type gallery's thumbnails", () => {
    it("are drawn from the newest source, however late older ones land", async () => {
        const old = deferred<Thumbnails>();
        const fresh = deferred<Thumbnails>();
        vi.mocked(api.thumbnails).mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
        draft.source = "bal";
        const a = draft.refreshThumbs();
        draft.source = "is";
        const b = draft.refreshThumbs();
        fresh.resolve({error: null, kinds: [{kind: "Bar", svg: "fresh", html: null, warnings: []}]});
        await b;
        old.resolve({error: null, kinds: [{kind: "Bar", svg: "old", html: null, warnings: []}]});
        await a;
        expect(draft.thumbs?.kinds[0]?.svg).toBe("fresh");
    });
});

describe("Lock Books", () => {
    it("asks about a changed block, and saves it by saving the draft", async () => {
        vi.mocked(api.inspect).mockResolvedValueOnce(inspected("bal"));
        await draft.load("bal");
        editor.draft = draft;
        expect(unsavedNow()).toEqual([]);
        draft.setSource("bal assets");
        const [edit] = unsavedNow();
        expect(edit?.what).toBe("the block you're editing");
        const save = vi.spyOn(editor, "saveDraft").mockImplementation(async () => {});
        // A save that was refused leaves the draft, and the books, open.
        expect(await edit?.save?.()).toBe(false);
        save.mockImplementation(async () => void (editor.draft = null));
        expect(await edit?.save?.()).toBe(true);
        save.mockRestore();
        expect(unsavedNow()).toEqual([]);
    });
});
