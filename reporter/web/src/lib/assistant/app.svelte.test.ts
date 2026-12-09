// The assistant's wiring to Reporter's app store (plan 57 phase 8): a write
// re-reads what is shown, "Open report" shows the report, and the chat store
// offers it.
import {describe, expect, it, vi} from "vitest";
import {assistantChat, booksChanged, openReport} from "./app.svelte";

describe("assistant wiring", () => {
    it("re-reads the folder and the report after the assistant writes", () => {
        const onChange = vi.fn();
        booksChanged({onChange});
        expect(onChange).toHaveBeenCalledWith([]);
    });

    it("opens the report a proposal wrote", () => {
        const open = vi.fn();
        openReport({open}, "reports/health.md");
        expect(open).toHaveBeenCalledWith("reports/health.md");
    });

    it("offers Open report on the app's chat", () => {
        expect(assistantChat.onOpenReport).not.toBeNull();
    });
});
