import {fireEvent, render, screen} from "@testing-library/svelte";
import {afterEach, describe, expect, it, vi} from "vitest";
import {keymap} from "#ui/keys/keymap.svelte.js";
import {fetchJournals} from "#lib/editor/api.js";
import {editor} from "#lib/editor/editor.svelte.js";
import JournalChooser from "./JournalChooser.svelte";

vi.mock("#lib/editor/api.js", () => ({fetchJournals: vi.fn()}));

afterEach(() => {
    vi.restoreAllMocks();
    keymap.reset();
});

describe("the Journals dialog", () => {
    it("keeps a journal the report reads that another one includes", async () => {
        const save = vi.spyOn(editor, "setJournals").mockResolvedValue(true);
        vi.mocked(fetchJournals).mockResolvedValue({
            journals: ["all.journal", "side.journal"],
            main: ["all.journal"],
            current: ["2026.journal"],
            entries: ["../2026.journal"],
        } as Awaited<ReturnType<typeof fetchJournals>>);
        render(JournalChooser);
        expect(((await screen.findByTestId("journal-2026.journal")) as HTMLInputElement).checked).toBe(true);
        await fireEvent.click(screen.getByTestId("journal-side.journal"));
        await fireEvent.click(screen.getByTestId("journals-save"));
        expect(save).toHaveBeenCalledWith(["side.journal", "2026.journal"]);
    });
});
