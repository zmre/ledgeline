// The expanded block's entries follow the block, and `y` copies what is shown.
import {render, screen} from "@testing-library/svelte";
import {flushSync} from "svelte";
import {afterEach, beforeEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {app} from "#lib/app.svelte.js";
import {fetchEntries} from "#lib/editor/api.js";
import type {Entries} from "#lib/editor/types.js";
import type {BlockResult} from "#lib/types.js";
import ExpandSheet from "./ExpandSheet.svelte";

vi.mock("#lib/editor/api.js", () => ({fetchEntries: vi.fn()}));

const block = (): BlockResult =>
    ({
        id: "lr-1",
        ordinal: 0,
        svg: null,
        html: "<p>x</p>",
        alt: "Rent",
        table: null,
        grid: null,
        error: null,
        command: "hledger bal rent",
        native: false,
    }) as unknown as BlockResult;
const entries = (text: string): Entries =>
    ({command: "hledger print rent", note: null, grid: {header: ["Entry"], rows: [{cells: [{text}], depth: 0, strong: false}]}}) as unknown as Entries;

const copied = vi.fn(() => Promise.resolve());
const press = (key: string): void => {
    keymap.handle(new KeyboardEvent("keydown", {key, cancelable: true}));
    flushSync();
};

beforeEach(() => {
    vi.mocked(fetchEntries).mockReset();
    copied.mockClear();
    vi.stubGlobal("navigator", {...navigator, clipboard: {writeText: copied}});
    app.path = "money.md";
    app.expand = {id: "lr-1"};
    app.expanded = block();
});
afterEach(() => {
    vi.unstubAllGlobals();
    keymap.reset();
    app.closeExpand();
    app.path = null;
});

describe("the expanded block's entries", () => {
    it("are listed again when the block is drawn again, over the old ones", async () => {
        vi.mocked(fetchEntries).mockResolvedValueOnce(entries("rent, March"));
        render(ExpandSheet);
        press("s");
        expect((await screen.findByTestId("expand-entries-table")).textContent).toContain("rent, March");
        let answer!: (value: Entries) => void;
        vi.mocked(fetchEntries).mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
        app.expanded = block();
        flushSync();
        expect(screen.getByTestId("expand-entries-table").textContent).toContain("rent, March");
        answer(entries("rent, April"));
        await vi.waitFor(() => expect(screen.getByTestId("expand-entries-table").textContent).toContain("rent, April"));
    });

    it("are not listed again when only hidden and shown", async () => {
        vi.mocked(fetchEntries).mockResolvedValue(entries("rent, March"));
        render(ExpandSheet);
        press("s");
        await screen.findByTestId("expand-entries-table");
        press("s");
        press("s");
        expect(fetchEntries).toHaveBeenCalledOnce();
    });

    it("have their own command, which `y` copies while they show", async () => {
        vi.mocked(fetchEntries).mockResolvedValue(entries("rent, March"));
        render(ExpandSheet);
        press("y");
        expect(copied).toHaveBeenLastCalledWith("hledger bal rent");
        press("s");
        await screen.findByTestId("expand-entries-table");
        expect(screen.getByTestId("expand-command").textContent?.trim()).toBe("hledger print rent");
        press("y");
        expect(copied).toHaveBeenLastCalledWith("hledger print rent");
    });
});
