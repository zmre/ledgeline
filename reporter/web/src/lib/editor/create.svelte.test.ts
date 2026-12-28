// Creating and duplicating: a second click while the first is under way
// makes nothing more.
import {beforeEach, describe, expect, it, vi} from "vitest";
import {deferred} from "#ui/testing/deferred.js";
import {app} from "../app.svelte.js";
import * as api from "./api.js";
import {EditorStore} from "./editor.svelte.js";

vi.mock("./api.js", () => ({createReport: vi.fn(), duplicateReport: vi.fn()}));
vi.mock("../app.svelte.js", () => ({app: {path: "a.md", editAfterLoad: null, say: vi.fn(), open: vi.fn(), loadFolder: vi.fn(() => Promise.resolve())}}));

const BODY = {kind: "starter", id: "money", folder: ""} as const;

beforeEach(() => vi.clearAllMocks());

describe("creating a report", () => {
    it("ignores a second create until the first is done", async () => {
        const made = deferred<{path: string}>();
        vi.mocked(api.createReport).mockReturnValue(made.promise);
        const editor = new EditorStore();
        const first = editor.create(BODY, false);
        void editor.create(BODY, false);
        made.resolve({path: "money.md"});
        await first;
        expect(api.createReport).toHaveBeenCalledTimes(1);
        await editor.create(BODY, false);
        expect(api.createReport).toHaveBeenCalledTimes(2);
    });

    it("ignores a second duplicate until the first is done", async () => {
        const made = deferred<{path: string}>();
        vi.mocked(api.duplicateReport).mockReturnValue(made.promise);
        const editor = new EditorStore();
        const first = editor.duplicate();
        void editor.duplicate();
        made.resolve({path: "a-2.md"});
        await first;
        expect(api.duplicateReport).toHaveBeenCalledTimes(1);
    });

    it("tells the caller the path it made before the report opens, and nothing when it failed", async () => {
        const onMade = vi.fn(() => expect(app.open).not.toHaveBeenCalled());
        vi.mocked(api.createReport).mockResolvedValueOnce({path: "money.md"});
        await new EditorStore().create(BODY, false, onMade);
        expect(onMade).toHaveBeenCalledExactlyOnceWith("money.md");
        vi.mocked(api.createReport).mockRejectedValueOnce(new Error("no"));
        await new EditorStore().create(BODY, false, onMade);
        expect(onMade).toHaveBeenCalledTimes(1);
    });
});
