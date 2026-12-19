// The `E` binding every tab shares: it neither fires nor shows unless the
// editor is available AND something is selected, and it sends what the tab
// says is selected.

import {afterEach, describe, expect, it, vi} from "vitest";

const store = vi.hoisted(() => ({editor: {available: false}, openInEditor: vi.fn(async () => {})}));
vi.mock("./store.svelte.js", () => store);

const {editorBinding, EDITOR_KEY} = await import("./binding.js");

afterEach(() => {
    store.editor.available = false;
    store.openInEditor.mockClear();
});

describe("UNIT editorBinding", () => {
    it("is capital E, labelled for the help sheet, once per press", () => {
        const binding = editorBinding("Journal", () => ({transaction: 3}));
        expect(binding).toMatchObject({keys: "E", label: "Open in your editor", group: "Journal", once: true});
        expect(EDITOR_KEY).toBe("E");
    });

    it("stays off while the editor isn't available, even with a selection", () => {
        const binding = editorBinding("Journal", () => ({transaction: 3}));
        expect(binding.enabled?.()).toBe(false);
    });

    it("stays off with nothing selected, even with the editor available", () => {
        store.editor.available = true;
        const binding = editorBinding("Budget", () => null);
        expect(binding.enabled?.()).toBe(false);
        binding.run();
        expect(store.openInEditor).not.toHaveBeenCalled();
    });

    it("opens the selection when both hold", () => {
        store.editor.available = true;
        let selected: Record<string, unknown> | null = {journalId: "budget.journal", line: 12};
        const binding = editorBinding("Budget", () => selected);
        expect(binding.enabled?.()).toBe(true);
        binding.run();
        expect(store.openInEditor).toHaveBeenCalledWith({journalId: "budget.journal", line: 12});
        // Read at the press, not when the binding was made.
        selected = {journalId: "other.journal", line: 1};
        binding.run();
        expect(store.openInEditor).toHaveBeenLastCalledWith({journalId: "other.journal", line: 1});
    });
});
