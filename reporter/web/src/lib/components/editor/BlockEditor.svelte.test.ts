// The block drawer's Save and Escape while a field is still being typed in.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {flushSync, tick} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {IS_MAC} from "#ui/keys/chord.js";
import {keymap} from "#ui/keys/keymap.svelte.js";
import * as api from "#lib/editor/api.js";
import {BlockDraft, editor} from "#lib/editor/editor.svelte.js";
import type {Built, Saved, Schema, SourceForm} from "#lib/editor/types.js";
import {commitOnBlur} from "#ui/testing/commitOnBlur.js";
import {deferred} from "#ui/testing/deferred.js";
import BlockEditor from "./BlockEditor.svelte";

vi.mock("#lib/editor/api.js", () => ({
    inspect: vi.fn(),
    buildSource: vi.fn(),
    addBlock: vi.fn(),
    saveBlock: vi.fn(() => Promise.resolve({id: "lr-1", snapshot: null, unused: []})),
    preview: vi.fn(() => new Promise(() => {})),
    thumbnails: vi.fn(() => new Promise(() => {})),
    fetchBooks: vi.fn(() => new Promise(() => {})),
}));
vi.mock("#lib/app.svelte.js", () => ({app: {path: "r.md", say: vi.fn(), focusAfterReload: vi.fn(), loadDetail: vi.fn()}}));

const FORM: SourceForm = {
    command: "bal",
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
};

const SCHEMA = {
    commands: [{name: "bal", flags: []}],
    kinds: [{name: "Bar", describe: "", options: [{name: "title", kind: "text", describe: "", help: null, choices: []}], common: null, openOptions: false}],
    commonOptions: [],
} as unknown as Schema;

function press(target: HTMLElement, key: string, mod = false): void {
    const event = new KeyboardEvent("keydown", {key, bubbles: true, cancelable: true, metaKey: mod && IS_MAC, ctrlKey: mod && !IS_MAC});
    target.dispatchEvent(event);
    if (!event.defaultPrevented) keymap.handle(event);
    flushSync();
}

async function type(testid: string, value: string): Promise<HTMLElement> {
    const field = screen.getByTestId(testid);
    field.focus();
    await fireEvent.input(field, {target: {value}});
    return field;
}

let undo: () => void;
let draft: BlockDraft;
beforeEach(async () => {
    undo = commitOnBlur();
    editor.schema = SCHEMA;
    vi.mocked(api.saveBlock).mockClear();
    vi.mocked(api.buildSource).mockReset();
    vi.mocked(api.inspect).mockResolvedValue({
        source: "bal",
        displays: [{type: "Bar", options: [], known: true, line: 3}],
        warnings: [],
        form: FORM,
        error: null,
        id: "lr-1",
    });
    draft = new BlockDraft("r.md", "lr-1", null, "rev", "bal\n\nBar\n");
    await draft.load("bal\n\nBar\n");
    editor.draft = draft;
});
afterEach(() => {
    undo();
    draft.dispose();
    editor.draft = null;
    keymap.reset();
});

const saved = (): string | undefined => vi.mocked(api.saveBlock).mock.calls[0]?.[2];

describe("a field still being typed in", () => {
    it("is part of what mod+s saves", async () => {
        draft.tab = "display";
        render(BlockEditor, {draft});
        press(await type("option-title", "Rent"), "s", true);
        await vi.waitFor(() => expect(saved()).toContain("title=Rent"));
    });

    it("counts as a change when Escape closes", async () => {
        draft.tab = "display";
        render(BlockEditor, {draft});
        press(await type("option-title", "Rent"), "Escape");
        expect(screen.getByTestId("confirm-discard")).toBeTruthy();
        expect(editor.draft).not.toBeNull();
    });

    it("survives switching tabs from the keyboard", async () => {
        draft.tab = "display";
        render(BlockEditor, {draft});
        press(await type("option-title", "Rent"), "1", true);
        await tick();
        expect(draft.body).toContain("title=Rent");
    });
});

describe("a builder change the server hasn't written yet", () => {
    it("is waited for by Save", async () => {
        let answer!: (built: Built) => void;
        vi.mocked(api.buildSource).mockReturnValueOnce(new Promise<Built>((resolve) => (answer = resolve)));
        render(BlockEditor, {draft});
        press(await type("builder-end", "2026-12-01"), "s", true);
        await tick();
        expect(api.saveBlock).not.toHaveBeenCalled();
        answer({source: "bal -e 2026-12-01", error: null});
        await vi.waitFor(() => expect(saved()).toContain("bal -e 2026-12-01"));
    });

    it("counts as a change when Escape closes", async () => {
        vi.mocked(api.buildSource).mockReturnValueOnce(new Promise<Built>(() => {}));
        render(BlockEditor, {draft});
        press(await type("builder-end", "2026-12-01"), "Escape");
        expect(editor.draft).not.toBeNull();
    });

    it("stops the save when it can't be written, and Save tries it again", async () => {
        vi.mocked(api.buildSource).mockRejectedValue(new Error("server gone"));
        render(BlockEditor, {draft});
        press(await type("builder-end", "2026-12-01"), "s", true);
        await vi.waitFor(() => expect(draft.saveError).toContain("server gone"));
        expect(api.saveBlock).not.toHaveBeenCalled();
        expect(draft.saving).toBe(false);
        vi.mocked(api.buildSource).mockResolvedValue({source: "bal -e 2026-12-01", error: null});
        await editor.saveDraft();
        expect(saved()).toContain("bal -e 2026-12-01");
    });
});

describe("the drawer's buttons", () => {
    it("name their keys as the platform writes them", () => {
        render(BlockEditor, {draft});
        const titles = [...document.querySelectorAll("button[title]")].map((b) => b.getAttribute("title"));
        expect(titles).toContain(`Save (${IS_MAC ? "⌘-s" : "Ctrl+s"})`);
        expect(titles.filter((t) => t?.includes("mod+"))).toEqual([]);
    });
});

describe("typing while the block saves", () => {
    const answer = (id: string, revision: string): Saved => ({path: "r.md", id, revision, snapshotsRemoved: [], unused: [], snapshot: null});

    it("keeps the drawer open with it, over the block just written", async () => {
        const first = deferred<Saved>();
        vi.mocked(api.saveBlock).mockReturnValueOnce(first.promise);
        draft.tab = "display";
        render(BlockEditor, {draft});
        press(await type("option-title", "Rent"), "s", true);
        await vi.waitFor(() => expect(api.saveBlock).toHaveBeenCalledTimes(1));
        const field = await type("option-title", "Rent and more");
        first.resolve(answer("lr-2", "rev-2"));
        await vi.waitFor(() => expect(draft.saving).toBe(false));
        expect(editor.draft).toBe(draft);
        expect((screen.getByTestId("option-title") as HTMLInputElement).value).toBe("Rent and more");
        expect(draft.dirty).toBe(true);
        press(field, "s", true);
        await vi.waitFor(() => expect(api.saveBlock).toHaveBeenCalledTimes(2));
        const [path, id, body, revision] = vi.mocked(api.saveBlock).mock.calls[1]!;
        expect([path, id, revision]).toEqual(["r.md", "lr-2", "rev-2"]);
        expect(body).toContain('title="Rent and more"');
    });

    it("turns a new block into the one it added, so the next save doesn't add another", async () => {
        const first = deferred<Saved>();
        vi.mocked(api.addBlock).mockReturnValueOnce(first.promise);
        draft.id = null;
        const done = editor.saveDraft();
        await vi.waitFor(() => expect(api.addBlock).toHaveBeenCalledTimes(1));
        draft.setSource("bal -Q");
        first.resolve(answer("lr-9", "rev-9"));
        await done;
        await editor.saveDraft();
        expect(api.addBlock).toHaveBeenCalledTimes(1);
        expect(vi.mocked(api.saveBlock).mock.calls[0]).toEqual(["r.md", "lr-9", "bal -Q\n\nBar\n", "rev-9"]);
        expect(editor.draft).toBeNull();
    });

    it("leaves another block's drawer alone when the first save lands", async () => {
        const first = deferred<Saved>();
        vi.mocked(api.saveBlock).mockReturnValueOnce(first.promise);
        const done = editor.saveDraft();
        await vi.waitFor(() => expect(api.saveBlock).toHaveBeenCalledTimes(1));
        const other = new BlockDraft("r.md", "lr-5", null, "rev", "bal\n");
        editor.draft = other;
        first.resolve(answer("lr-2", "rev-2"));
        await done;
        expect(editor.draft).toBe(other);
        other.dispose();
    });
});
