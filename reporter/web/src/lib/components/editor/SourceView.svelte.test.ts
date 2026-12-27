// The report's markdown: what is typed while a save is under way, and the discard banner.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {deferred, type Deferred} from "#ui/testing/deferred.js";
import * as api from "#lib/editor/api.js";
import {editor} from "#lib/editor/editor.svelte.js";
import type {Saved} from "#lib/editor/types.js";
import SourceView from "./SourceView.svelte";

vi.mock("#lib/editor/api.js", () => ({
    fetchSource: vi.fn(() => Promise.resolve({path: "r.md", text: "one", revision: "r1", blocks: []})),
    saveSource: vi.fn(),
}));
vi.mock("#lib/app.svelte.js", () => ({app: {path: "r.md", say: vi.fn(), loadDetail: vi.fn()}}));

const saved = (revision: string): Saved => ({path: "r.md", id: null, revision, snapshotsRemoved: [], unused: [], snapshot: null});
let answer: Deferred<Saved>;

beforeEach(async () => {
    answer = deferred();
    vi.mocked(api.saveSource).mockReset().mockReturnValue(answer.promise);
    await editor.openSource();
});
afterEach(() => {
    editor.sourceView = null;
    keymap.reset();
});

describe("saving the markdown", () => {
    it("closes when nothing was typed since", async () => {
        editor.sourceView!.text = "two";
        const done = editor.saveSourceView();
        answer.resolve(saved("r2"));
        await done;
        expect(editor.sourceView).toBeNull();
    });

    it("stays open with what was typed during the save, over the revision it wrote", async () => {
        editor.sourceView!.text = "two";
        const done = editor.saveSourceView();
        editor.sourceView!.text = "two and a half";
        answer.resolve(saved("r2"));
        await done;
        expect(editor.sourceView).toMatchObject({text: "two and a half", original: "two", revision: "r2", saving: false});
        void editor.saveSourceView();
        expect(api.saveSource).toHaveBeenLastCalledWith("r.md", "two and a half", "r2");
    });
});

describe("the discard banner", () => {
    it("has a button that discards", async () => {
        editor.sourceView!.text = "two";
        render(SourceView, {view: editor.sourceView!});
        await fireEvent.click(screen.getByRole("button", {name: "Close"}));
        await tick();
        expect(editor.sourceView).not.toBeNull();
        await fireEvent.click(screen.getByRole("button", {name: "Discard"}));
        expect(editor.sourceView).toBeNull();
    });
});
