// Add a block: the ready-made ones and the trackers' in one filtered list,
// and the tag that Spending by tag asks for, all from the filter field.
import {fireEvent, render, screen} from "@testing-library/svelte";
import {tick} from "svelte";
import {beforeEach, describe, expect, it, vi} from "vitest";
import * as api from "#lib/editor/api.js";
import {editor} from "#lib/editor/editor.svelte.js";
import type {ReadyBlocks} from "#lib/editor/types.js";
import AddBlockDialog from "./AddBlockDialog.svelte";

const READY: ReadyBlocks = {
    blocks: [
        {id: "top-payees", label: "Top payees", note: "who the money went to", body: "PAYEES"},
        {id: "spending-by-tag", label: "Spending by tag…", note: "asks which tag", body: null},
    ],
    tags: [
        {name: "trip", body: "BY TRIP"},
        {name: "class", body: "BY CLASS"},
    ],
};
vi.mock("#lib/editor/api.js", () => ({
    fetchTrackerBlocks: vi.fn(() => Promise.resolve([{account: "fitness:run", kind: "sum", body: "RUN"}])),
    fetchReadyBlocks: vi.fn(),
}));
vi.mock("#lib/app.svelte.js", () => ({app: {path: "r.md", current: null}}));

const addBody = vi.spyOn(editor, "addBody").mockResolvedValue();
beforeEach(() => {
    addBody.mockClear();
    editor.addOpen = true;
    vi.mocked(api.fetchReadyBlocks).mockResolvedValue(READY);
});

async function open(): Promise<HTMLElement> {
    render(AddBlockDialog);
    await vi.waitFor(() => screen.getByTestId("add-tracker-fitness:run"));
    return screen.getByTestId("add-filter");
}
const press = async (field: HTMLElement, ...keys: string[]): Promise<void> => {
    for (const key of keys) await fireEvent.keyDown(field, {key});
};
const type = (field: HTMLElement, value: string): Promise<boolean> => fireEvent.input(field, {target: {value}});
const options = (): string[] => screen.getAllByRole("option").map((row) => row.querySelector("span")?.textContent ?? "");

describe("add a block", () => {
    it("lists a blank block, the ready-made ones and the trackers', and adds the chosen one", async () => {
        const field = await open();
        expect(document.activeElement).toBe(field);
        expect(options()).toEqual(["A new block…", "Top payees", "Spending by tag…", "fitness:run"]);
        await press(field, "ArrowDown", "Enter");
        expect(addBody).toHaveBeenCalledExactlyOnceWith("PAYEES");
    });

    describe("while the ready-made blocks are on their way", () => {
        let arrive: (blocks: ReadyBlocks) => void = () => undefined;
        beforeEach(() => {
            const {promise, resolve} = Promise.withResolvers<ReadyBlocks>();
            arrive = resolve;
            vi.mocked(api.fetchReadyBlocks).mockReturnValue(promise);
        });
        const arrived = async (): Promise<void> => {
            arrive(READY);
            await vi.waitFor(() => screen.getByTestId("add-ready-top-payees"));
        };

        it("adds the block that was highlighted, wherever it is in the list by then", async () => {
            const field = await open();
            await press(field, "ArrowDown");
            await arrived();
            const picked = screen.getByRole("option", {selected: true});
            expect(picked.textContent).toContain("fitness:run");
            expect(field.getAttribute("aria-activedescendant")).toBe(picked.id);
            await press(field, "Enter");
            expect(addBody).toHaveBeenCalledExactlyOnceWith("RUN");
        });

        it("picks the first match among them for what was typed before", async () => {
            const field = await open();
            await type(field, "payees");
            await arrived();
            await press(field, "Enter");
            expect(addBody).toHaveBeenCalledExactlyOnceWith("PAYEES");
        });
    });

    it("filters all of them at once", async () => {
        const field = await open();
        await type(field, "run");
        expect(options()).toEqual(["A new block…", "fitness:run"]);
        await press(field, "Enter");
        expect(addBody).toHaveBeenCalledExactlyOnceWith("RUN");
        await type(field, "zzz");
        expect(screen.getByTestId("add-block").textContent).toContain("Nothing matches “zzz”");
    });

    it("asks for the tag, and Escape goes back before it closes", async () => {
        const field = await open();
        await type(field, "tag");
        await press(field, "Enter");
        expect(screen.getByRole("dialog", {name: "Spending by which tag?"})).toBeTruthy();
        expect(options()).toEqual(["trip", "class"]);
        expect((field as HTMLInputElement).value).toBe("");
        expect(document.activeElement).toBe(field);

        await press(field, "Escape");
        await tick();
        expect(options()).toHaveLength(4);
        expect(editor.addOpen).toBe(true);

        await type(field, "tag");
        await press(field, "Enter");
        await type(field, "cla");
        await press(field, "Enter");
        expect(addBody).toHaveBeenCalledExactlyOnceWith("BY CLASS");

        await press(field, "Escape", "Escape");
        expect(editor.addOpen).toBe(false);
    });

    it("says so when no expense has a tag", async () => {
        vi.mocked(api.fetchReadyBlocks).mockResolvedValue({...READY, tags: []});
        await open();
        await fireEvent.click(screen.getByTestId("add-ready-spending-by-tag"));
        expect(screen.queryAllByRole("option")).toEqual([]);
        expect(screen.getByTestId("add-block").textContent).toContain("None of your expenses has a tag");
        await fireEvent.click(screen.getByTestId("add-back"));
        expect(options()).toHaveLength(4);
    });
});
